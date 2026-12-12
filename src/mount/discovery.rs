//! The lazy discovery pass: adoption of unowned mounts, custom-mount target
//! probes, and the mounts view's refresh heartbeat.
//!
//! One background task loops while the mounts view is current: it runs a pass
//! on the blocking pool (a `spawn_blocking` per tick, so a slow `target`
//! command never occupies an async worker), then asks the view to repopulate.
//! Repopulating re-derives every row's state, so the same cadence both adopts
//! new mounts and keeps `●`/`○` honest. With no mounts view current the task
//! sleeps on [`WAKE`] and costs nothing.

use std::{
    sync::{
        LazyLock, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use crate::run::{action::FsAction, state::GLOBAL};

use super::{
    MountRegistry, MountRow, MountState, MountStatus, MountStrategy, custom, source_key,
    sys::{self, DiscoveredMount, MountTable},
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::same_device;

/// Whether a mounts view is current. The view stack is thread-local, so view
/// transitions publish their visibility here instead.
static VIEW_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Wakes the discovery task: view activation, and manual refresh.
static WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

/// Whether the discovery task has been spawned.
static STARTED: OnceLock<()> = OnceLock::new();

/// Whether at least one discovery pass has completed since the current mounts
/// view visit started, so the initial empty listing before the first scan does
/// not flash a false "Nothing mounted" toast.
static VISIT_SCANNED: AtomicBool = AtomicBool::new(false);

type Snapshot = Vec<(MountRow, MountState)>;

/// Last `(row, state)` snapshot rendered by the mounts view, so unchanged
/// discovery passes skip reloading the picker.
static LAST_RENDERED: LazyLock<Mutex<Option<Snapshot>>> = LazyLock::new(|| Mutex::new(None));

/// Period between discovery passes, from `[views.mounts] poll_ms`. `0` disables
/// periodic passes: the view then refreshes on entry and on manual refresh only.
/// Overwritten from the config before the loop starts.
static PASS_INTERVAL_MS: AtomicU64 = AtomicU64::new(2000);

/// Set the period between discovery passes.
pub fn set_poll_interval(interval: Duration) {
    PASS_INTERVAL_MS.store(interval.as_millis() as u64, Ordering::Release);
}

/// Whether a pass also lists the unmounted filesystems the platform reports,
/// from `[views.mounts] show_unmounted_volumes`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
static SHOW_UNMOUNTED_VOLUMES: AtomicBool = AtomicBool::new(false);

/// Set whether passes list unmounted filesystems as mountable rows.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn set_show_unmounted_volumes(show: bool) {
    SHOW_UNMOUNTED_VOLUMES.store(show, Ordering::Release);
}

fn poll_interval() -> Duration {
    Duration::from_millis(PASS_INTERVAL_MS.load(Ordering::Acquire))
}

/// Clear the per-visit discovery completion flag when entering the mounts view.
pub fn reset_visit_scanned() {
    VISIT_SCANNED.store(false, Ordering::Release);
    *LAST_RENDERED.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Record the mounts snapshot most recently rendered by the view.
pub fn record_rendered(rows: &[(MountRow, MountState)]) {
    *LAST_RENDERED.lock().unwrap_or_else(|p| p.into_inner()) = Some(rows.to_vec());
}

/// Whether at least one discovery pass has completed during this view visit.
pub fn visit_scanned() -> bool {
    VISIT_SCANNED.load(Ordering::Acquire)
}

/// Whether a mounts view is current, i.e. whether discovery is worth running.
pub fn is_view_active() -> bool {
    VIEW_ACTIVE.load(Ordering::Acquire)
}

/// Refresh an open mounts view with the registry's current rows.
pub fn reload_if_active() {
    if is_view_active() {
        GLOBAL::send_action(FsAction::ReloadMounts);
    }
}

/// Publish whether a mounts view is current. Activation starts the discovery
/// task (once) and runs a pass right away; leaving the view parks the task.
/// Publishing the state it already holds does nothing: view transitions that
/// keep the mounts view current (prompt toggles) must not wake a new pass.
pub fn set_view_active(active: bool) {
    if VIEW_ACTIVE.swap(active, Ordering::AcqRel) == active {
        return;
    }
    if active {
        STARTED.get_or_init(|| {
            tokio::spawn(discovery_loop());
        });
        WAKE.notify_one();
    } else {
        *LAST_RENDERED.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

/// Run a discovery pass now, without waiting out the poll interval.
pub fn trigger_now() {
    WAKE.notify_one();
}

/// The discovery task: a pass every poll interval while the view is current,
/// parked on [`WAKE`] otherwise. A zero interval parks the task on [`WAKE`]
/// after each pass.
async fn discovery_loop() {
    loop {
        if !is_view_active() {
            WAKE.notified().await;
            continue;
        }

        let changed = tokio::task::spawn_blocking(run_discovery_and_diff)
            .await
            .unwrap_or(false);

        if changed && is_view_active() {
            GLOBAL::send_action(FsAction::ReloadMounts);
        }

        let interval = poll_interval();
        if interval.is_zero() {
            WAKE.notified().await;
        } else {
            tokio::select! {
                _ = tokio::time::sleep(interval) => {}
                _ = WAKE.notified() => {}
            }
        }
    }
}

fn run_discovery_and_diff() -> bool {
    run_discovery_pass();
    let current = MountRegistry::rows_with_state();
    let mut last = LAST_RENDERED.lock().unwrap_or_else(|p| p.into_inner());
    if last.as_ref() == Some(&current) {
        false
    } else {
        *last = Some(current);
        true
    }
}

/// One pass: refresh the mount table, resolve the custom mounts, and adopt the
/// mounts nothing owns yet.
pub fn run_discovery_pass() {
    let table = MountTable::load();
    sys::update_cached_mount_table(table.clone());

    let custom_dests = custom::probe_all(&table);
    MountRegistry::clear_stale_errors(&table);
    MountRegistry::remove_remote_at(&custom_dests);
    let known = MountRegistry::rows();

    for found in sys::discover_all(&table) {
        match found {
            DiscoveredMount::Dmg { source, dest } => {
                // a live or in-flight row for the destination already stands
                // for this mount, whichever image it was attached from
                let taken = known.iter().any(|row| {
                    row.dest.as_deref() == Some(dest.as_path())
                        && (row.status == MountStatus::Pending || row.is_live_with(&table))
                });
                if !taken {
                    // the registry compares sources raw (see
                    // `flight::FlightKey`), so adoption registers the canonical
                    // key
                    let fs_type = table.fstype_of(&dest).unwrap_or_default();
                    MountRegistry::register(
                        MountRow::adopted(source_key(&source), dest).with_fs_type(fs_type),
                    );
                }
            }
            DiscoveredMount::External { device, dest } => {
                // registering replaces an inactive row of the same device, so
                // only a live one is worth skipping
                let taken = known.iter().any(|row| {
                    row.strategy == MountStrategy::External
                        && row.dest.as_deref() == Some(dest.as_path())
                        && (row.status == MountStatus::Pending || row.is_live_with(&table))
                });
                if !taken {
                    let fs_type = table.fstype_of(&dest).unwrap_or_default();
                    MountRegistry::register(MountRow::external(device, dest).with_fs_type(fs_type));
                }
            }
            DiscoveredMount::Remote {
                source,
                dest,
                fstype,
            } => {
                // a custom mount owns its target: the network mount below it
                // is an implementation detail, not a row of its own
                if custom_dests.iter().any(|custom_dest| custom_dest == &dest) {
                    continue;
                }
                let taken = known.iter().any(|row| {
                    row.strategy == MountStrategy::Remote
                        && row.dest.as_deref() == Some(dest.as_path())
                });
                if !taken {
                    MountRegistry::register(MountRow::remote(source, dest).with_fs_type(fstype));
                }
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if SHOW_UNMOUNTED_VOLUMES.load(Ordering::Acquire) {
        adopt_unmounted_volumes(&table);
    }

    VISIT_SCANNED.store(true, Ordering::Release);
}

/// Register a destination-less row for every unmounted filesystem the backend
/// reports, and drop the rows whose device it no longer reports.
///
/// Mounted rows stay the mount table's business: a device the kernel says is
/// mounted is left to `sys` (the daemon can lag a manual mount), and a row that
/// already stands for the device keeps its history, error included. A reported
/// row stands for a device rather than for session history, so an unplugged
/// drive takes its row with it; a row that failed or is mid-mount keeps its
/// place until it settles.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn adopt_unmounted_volumes(table: &MountTable) {
    let Some(volumes) = super::backend::unmounted_volumes() else {
        return;
    };

    for row in MountRegistry::rows() {
        if row.strategy != MountStrategy::External
            || row.dest.is_some()
            || row.status != MountStatus::Success
        {
            continue;
        }
        if !volumes
            .iter()
            .any(|volume| same_device(&volume.device, &row.source))
        {
            MountRegistry::remove(row.id);
        }
    }

    let known = MountRegistry::rows();
    for volume in volumes {
        let listed = known.iter().any(|row| {
            row.strategy == MountStrategy::External && same_device(&row.source, &volume.device)
        });
        let mounted = table
            .entries()
            .iter()
            .any(|entry| same_device(&entry.source, &volume.device));
        if listed || mounted {
            continue;
        }
        MountRegistry::register(
            MountRow::external_device(volume.device, volume.label).with_fs_type(volume.fs_type),
        );
    }
}
