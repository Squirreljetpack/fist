use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use crate::{
    db::{DbTable, Entry, zoxide::HistoryConfig},
    mount::health,
    run::item::EntryKind,
};

pub use crate::mount::MountTable;

const REMOTE_PROBE_TIMEOUT: Duration = Duration::from_millis(1200);
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(25);
const REMOTE_BATCH_SIZE: usize = 8;

/// Outcome of probing a path on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    Found(EntryKind),
    Missing,
    TimedOut,
    Cancelled,
}

struct PendingRemoteProbe {
    mount: PathBuf,
    stuck: Arc<AtomicBool>,
    rx: mpsc::Receiver<Option<EntryKind>>,
}

fn spawn_remote_probe(
    mount: &Path,
    path: &Path,
    resolve_symlinks: bool,
    expect_dir: Option<bool>,
) -> PendingRemoteProbe {
    let (tx, rx) = mpsc::sync_channel(1);
    let stuck = Arc::new(AtomicBool::new(true));
    let stuck_thread = Arc::clone(&stuck);
    let path_owned = path.to_path_buf();

    // Use a detached OS thread rather than tokio::spawn_blocking so an
    // uninterruptible network stat() cannot exhaust Tokio's blocking pool.
    let _ = std::thread::Builder::new()
        .name("fs-probe".into())
        .spawn(move || {
            let res = EntryKind::probe_existing(&path_owned, resolve_symlinks, expect_dir);
            stuck_thread.store(false, Ordering::Release);
            let _ = tx.send(res);
        });

    PendingRemoteProbe {
        mount: mount.to_path_buf(),
        stuck,
        rx,
    }
}

fn await_remote_probe(
    pending: PendingRemoteProbe,
    deadline: Instant,
    is_cancelled: &dyn Fn() -> bool,
) -> ProbeOutcome {
    loop {
        if is_cancelled() {
            return ProbeOutcome::Cancelled;
        }
        let now = Instant::now();
        if now >= deadline {
            health::mark_timed_out(&pending.mount, pending.stuck);
            return ProbeOutcome::TimedOut;
        }
        let step = (deadline - now).min(CANCEL_POLL_INTERVAL);
        match pending.rx.recv_timeout(step) {
            Ok(Some(kind)) => return ProbeOutcome::Found(kind),
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => return ProbeOutcome::Missing,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

enum LocalProbe {
    Found(EntryKind),
    Missing,
    RemoteSymlink(PathBuf),
}

fn probe_local_fast(
    mounts: &MountTable,
    path: &Path,
    resolve_symlinks: bool,
    expect_dir: Option<bool>,
) -> LocalProbe {
    let Ok(sym) = std::fs::symlink_metadata(path) else {
        return LocalProbe::Missing;
    };

    if sym.file_type().is_symlink() {
        if resolve_symlinks && let Some(want_dir) = expect_dir {
            return if want_dir && sym.is_dir() {
                LocalProbe::Found(EntryKind::Dir)
            } else if !want_dir && sym.is_file() {
                LocalProbe::Found(EntryKind::File)
            } else {
                LocalProbe::Missing
            };
        }
        if let Ok(target) = std::fs::read_link(path) {
            let resolved = if target.is_absolute() {
                target
            } else if let Some(parent) = path.parent() {
                parent.join(target)
            } else {
                target
            };
            if let Some(remote_mount) = mounts.non_local_mount(&resolved) {
                return LocalProbe::RemoteSymlink(remote_mount.to_path_buf());
            }
        }
        return match EntryKind::probe_following(path) {
            Some(kind) => LocalProbe::Found(kind),
            None => LocalProbe::Missing,
        };
    }

    if resolve_symlinks && let Some(want_dir) = expect_dir {
        return if want_dir && sym.is_dir() {
            LocalProbe::Found(EntryKind::Dir)
        } else if !want_dir && sym.is_file() {
            LocalProbe::Found(EntryKind::File)
        } else {
            LocalProbe::Missing
        };
    }

    LocalProbe::Found(if sym.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    })
}

/// Probe a local path directly, routing through the remote mount guard if a
/// local symlink points onto a non-local mount.
fn probe_local(
    mounts: &MountTable,
    path: &Path,
    resolve_symlinks: bool,
    expect_dir: Option<bool>,
    is_cancelled: &dyn Fn() -> bool,
) -> ProbeOutcome {
    match probe_local_fast(mounts, path, resolve_symlinks, expect_dir) {
        LocalProbe::Found(kind) => ProbeOutcome::Found(kind),
        LocalProbe::Missing => ProbeOutcome::Missing,
        LocalProbe::RemoteSymlink(remote_mount) => {
            if health::is_blocked(&remote_mount) {
                return ProbeOutcome::TimedOut;
            }
            let pending = spawn_remote_probe(&remote_mount, path, resolve_symlinks, expect_dir);
            await_remote_probe(pending, Instant::now() + REMOTE_PROBE_TIMEOUT, is_cancelled)
        }
    }
}

/// Probe `path` safely off the render thread, using `mounts` to isolate and
/// time out slow/unresponsive non-local mounts.
pub fn probe_path_guarded(
    mounts: &MountTable,
    path: &Path,
    resolve_symlinks: bool,
    expect_dir: Option<bool>,
    is_cancelled: &dyn Fn() -> bool,
) -> ProbeOutcome {
    if is_cancelled() {
        return ProbeOutcome::Cancelled;
    }
    if let Some(remote_mount) = mounts.non_local_mount(path) {
        if health::is_blocked(remote_mount) {
            return ProbeOutcome::TimedOut;
        }
        let pending = spawn_remote_probe(remote_mount, path, resolve_symlinks, expect_dir);
        return await_remote_probe(pending, Instant::now() + REMOTE_PROBE_TIMEOUT, is_cancelled);
    }
    probe_local(mounts, path, resolve_symlinks, expect_dir, is_cancelled)
}

fn fallback_kind(table: DbTable) -> EntryKind {
    match table {
        DbTable::dirs => EntryKind::Dir,
        _ => EntryKind::File,
    }
}

/// Filters `entries` according to `config` and `table`, probing each kept
/// entry's [`EntryKind`] off the render thread and streaming results with their
/// SQL rank (`0..`) to `on_entry`.
///
/// Local entries stream immediately in Pass 1 (`< 1ms`), while non-local
/// entries run in Pass 2 with bounded parallelism and per-probe timeouts guarded
/// by [`crate::mount::health`]. Stops early when `is_cancelled()` returns `true`
/// or `on_entry` returns `false`.
pub fn filter_entries_while(
    entries: Vec<Entry>,
    config: &HistoryConfig,
    table: DbTable,
    is_cancelled: impl Fn() -> bool + Sync,
    mut on_entry: impl FnMut(usize, Entry, EntryKind) -> bool,
) -> usize {
    let entries: Vec<Entry> = entries
        .into_iter()
        .filter(|e| config.filter_in_memory(e))
        .collect();
    if entries.is_empty() || is_cancelled() {
        return 0;
    }

    let mounts = MountTable::load();
    let expect_dir = match table {
        DbTable::dirs => Some(true),
        DbTable::files => Some(false),
        _ => None,
    };

    let fallback = fallback_kind(table);

    if config.show_missing {
        let mut kept = 0;
        for (rank, entry) in entries.into_iter().enumerate() {
            if is_cancelled() {
                break;
            }
            let kind = if config.is_unchecked(&entry.path)
                || mounts.non_local_mount(&entry.path).is_some()
            {
                fallback
            } else {
                match probe_local_fast(&mounts, &entry.path, false, None) {
                    LocalProbe::Found(k) => k,
                    LocalProbe::Missing | LocalProbe::RemoteSymlink(_) => fallback,
                }
            };
            if !on_entry(rank, entry, kind) {
                break;
            }
            kept += 1;
        }
        return kept;
    }

    let mut kept = 0;
    let mut remote_entries: Vec<(usize, Entry, PathBuf)> = Vec::new();

    // Pass 1: probe and push all local entries immediately so slow remote
    // mounts never delay opening the view.
    for (rank, entry) in entries.into_iter().enumerate() {
        if is_cancelled() {
            return kept;
        }
        if config.is_unchecked(&entry.path) {
            if !on_entry(rank, entry, fallback) {
                return kept;
            }
            kept += 1;
            continue;
        }
        if let Some(remote_mount) = mounts.non_local_mount(&entry.path) {
            if !health::is_blocked(remote_mount) {
                remote_entries.push((rank, entry, remote_mount.to_path_buf()));
            }
            continue;
        }

        match probe_local_fast(&mounts, &entry.path, config.resolve_symlinks, expect_dir) {
            LocalProbe::Found(kind) => {
                if !on_entry(rank, entry, kind) {
                    return kept;
                }
                kept += 1;
            }
            LocalProbe::Missing => {}
            LocalProbe::RemoteSymlink(remote_mount) => {
                if !health::is_blocked(&remote_mount) {
                    remote_entries.push((rank, entry, remote_mount));
                }
            }
        }
    }

    if remote_entries.is_empty() || is_cancelled() {
        return kept;
    }

    // Pass 2: probe deferred non-local entries with bounded concurrency and
    // per-probe timeouts, skipping mounts once they time out.
    struct InFlight {
        rank: usize,
        entry: Entry,
        deadline: Instant,
        pending: PendingRemoteProbe,
    }

    let mut remote_iter = remote_entries.into_iter().peekable();
    let mut in_flight: Vec<InFlight> = Vec::with_capacity(REMOTE_BATCH_SIZE);

    while remote_iter.peek().is_some() || !in_flight.is_empty() {
        if is_cancelled() {
            return kept;
        }
        while in_flight.len() < REMOTE_BATCH_SIZE {
            let Some((rank, entry, mount)) = remote_iter.next() else {
                break;
            };
            if health::is_blocked(&mount) {
                continue;
            }
            let pending =
                spawn_remote_probe(&mount, &entry.path, config.resolve_symlinks, expect_dir);
            in_flight.push(InFlight {
                rank,
                entry,
                deadline: Instant::now() + REMOTE_PROBE_TIMEOUT,
                pending,
            });
        }
        if in_flight.is_empty() {
            break;
        }

        let now = Instant::now();
        let mut next = Vec::with_capacity(in_flight.len());
        let mut progressed = false;

        for item in in_flight {
            if now >= item.deadline {
                health::mark_timed_out(&item.pending.mount, item.pending.stuck);
                progressed = true;
                continue;
            }
            match item.pending.rx.try_recv() {
                Ok(Some(kind)) => {
                    progressed = true;
                    if !on_entry(item.rank, item.entry, kind) {
                        return kept;
                    }
                    kept += 1;
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    progressed = true;
                }
                Err(mpsc::TryRecvError::Empty) => next.push(item),
            }
        }
        in_flight = next;

        if !progressed && !in_flight.is_empty() {
            let earliest = in_flight.iter().map(|i| i.deadline).min().unwrap_or(now);
            let step = earliest
                .saturating_duration_since(Instant::now())
                .min(CANCEL_POLL_INTERVAL);
            if !step.is_zero() {
                std::thread::sleep(step);
            }
        }
    }

    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{abspath::AbsPath, mount::SystemMount};

    fn mount(
        mount_point: &str,
        is_local: bool,
    ) -> SystemMount {
        SystemMount {
            mount_point: PathBuf::from(mount_point),
            source: PathBuf::from("/dev/test"),
            fstype: if is_local { "ext4" } else { "nfs4" }.to_string(),
            is_local,
        }
    }

    #[test]
    fn mount_table_picks_deepest_prefix() {
        let table =
            MountTable::from_entries(vec![mount("/", true), mount("/Users/test/archr", false)]);

        assert_eq!(table.non_local_mount(Path::new("/Users/test/local")), None);
        assert_eq!(
            table.non_local_mount(Path::new("/Users/test/archr2/file")),
            None
        );
        assert_eq!(
            table.non_local_mount(Path::new("/Users/test/archr/Downloads")),
            Some(Path::new("/Users/test/archr"))
        );
    }

    #[test]
    fn filter_entries_while_resolves_kind_and_respects_stop() {
        let dir = tempfile::tempdir().unwrap();
        let file_a = dir.path().join("a.txt");
        let file_b = dir.path().join("b.txt");
        let missing = dir.path().join("missing.txt");
        std::fs::write(&file_a, b"a").unwrap();
        std::fs::write(&file_b, b"b").unwrap();

        let entries = vec![
            Entry::new("a", AbsPath::new_unchecked(&file_a)),
            Entry::new("missing", AbsPath::new_unchecked(&missing)),
            Entry::new("b", AbsPath::new_unchecked(&file_b)),
        ];

        let cfg = HistoryConfig::default();
        let mut seen = Vec::new();
        let kept = filter_entries_while(
            entries.clone(),
            &cfg,
            DbTable::files,
            || false,
            |rank, e, kind| {
                seen.push((rank, e.name, kind));
                true
            },
        );
        assert_eq!(kept, 2);
        assert_eq!(
            seen,
            vec![
                (0, "a".to_string(), EntryKind::File),
                (2, "b".to_string(), EntryKind::File),
            ]
        );

        let mut stopped = Vec::new();
        let kept = filter_entries_while(
            entries,
            &cfg,
            DbTable::files,
            || false,
            |rank, e, kind| {
                stopped.push((rank, e.name, kind));
                false
            },
        );
        assert_eq!(kept, 0);
        assert_eq!(stopped.len(), 1);
    }

    #[test]
    fn await_remote_probe_marks_timeout_and_blocks_subsequent_checks() {
        let mount = PathBuf::from("/__test_unresponsive_mount__");
        let (tx, rx) = mpsc::sync_channel::<Option<EntryKind>>(1);
        let stuck = Arc::new(AtomicBool::new(true));
        let pending = PendingRemoteProbe {
            mount: mount.clone(),
            stuck: Arc::clone(&stuck),
            rx,
        };

        let outcome =
            await_remote_probe(pending, Instant::now() + Duration::from_millis(10), &|| {
                false
            });
        assert_eq!(outcome, ProbeOutcome::TimedOut);
        assert!(health::is_blocked(&mount));

        // Releasing the stuck flag still respects the cooldown, and cleaning up
        // avoids polluting other tests.
        stuck.store(false, Ordering::Release);
        drop(tx);
        health::clear(&mount);
    }
}
