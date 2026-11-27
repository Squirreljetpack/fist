//! Execution logic for queued items.
//!
//! [`perform`] runs one row: blocking submission and execution work
//! (`copy`/`move` engine submission, Lua scripts, symlinks) is spawned on the
//! blocking pool so metadata/claim checks never stall the main thread.
//! Transfers require a navigation directory to resolve their destination;
//! without one they are left pending for a later dispatch. Engine-backed rows
//! are finalized asynchronously by the pump. Also provides
//! [`QUEUE::check_validity`], which marks pending items whose source paths no
//! longer exist as [`QueueItemState::PendingErr`].

use super::*;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use cba::bs::symlink;

use crate::{
    cli::paths::actions_dir,
    lua::{execute, load_script},
    run::{
        item::short_display,
        state::{GLOBAL, MENU_ACTIONS, TOAST, ToastStyle},
    },
};

/// Runs one row. `item.data` is task input: the **resolved destination**
/// for transfers (dispatch already folded nav in and filtered unresolvable
/// or identity rows), the script destination for custom kinds. Transfer
/// rows carry exactly one source.
///
/// By value so ownership can move into spawned closures; the row in
/// `QUEUE_STATE` shares its status atomics, so every update here is
/// visible to the UI.
pub fn perform(
    item: QueueItem,
    nav: Option<AbsPath>,
) {
    log::debug!("Transferring: {item:?}");

    item.status.state.store(QueueItemState::Started);

    match item.kind.as_str() {
        "extract" => {
            let Some(source) = item.src.first().cloned() else {
                log::error!("extract row has no source: {item:?}");
                item.status.state.store(QueueItemState::CompleteErr);
                return;
            };
            let dest = (!item.data.is_empty()).then(|| PathBuf::from(&item.data));
            super::spawn_extract_submit(source, dest, nav, item.status);
        }
        "symlink" => {
            // dispatch already resolved the destination into `data`, same
            // as copy/move; an empty `data` means the row bypassed dispatch
            if item.data.is_empty() {
                log::error!("symlink row with unresolved destination: {item:?}");
                item.status.state.store(QueueItemState::CompleteErr);
                return;
            }
            let dest = PathBuf::from(&item.data);
            // symlinking onto itself is pointless; PendingErr matches
            // dispatch's identity handling — such a row can never execute,
            // so it must not stay re-selectable
            if is_identity_transfer(&item, &dest) {
                TOAST::push_skipped();
                item.status.state.store(QueueItemState::PendingErr);
                return;
            }
            let source = item.src.first().cloned();
            TASKS::spawn_blocking("queue symlink", move || {
                let result = match source {
                    Some(path) => symlink(&path, &dest, true)
                        .map(|_| ())
                        .map_err(|e| e.to_string()),
                    None => Err("symlink row has no source".into()),
                };
                finish_inline(item, result);
            });
        }
        "none" => {
            // the kind is reserved; queue rows may still be enqueued
            // under it as an explicit no-op
            item.status.state.store(QueueItemState::CompleteOk);
            QUEUE_ACTION_HISTORY.lock().unwrap().push(item);
        }
        // builtin transfers: resolve params from config + row options on the
        // dispatching thread, then submit on the blocking pool so metadata
        // checks and destination claims never block the main thread. Rows
        // arrive pre-resolved and pre-filtered: unresolvable and identity
        // moves/symlinks were dropped by dispatch before counting.
        "copy" | "move" => {
            let Some(source) = item.src.first() else {
                log::error!("{} row has no source: {item:?}", item.kind);
                item.status.state.store(QueueItemState::CompleteErr);
                return;
            };
            // the queue-row kind picks the config section and drives
            // TransferParams.r#move; the row's option overrides then refine
            // the per-row conflict/root strategies
            let defaults = if item.kind == "copy" {
                &GLOBAL::cfg().queue.copy
            } else {
                &GLOBAL::cfg().queue.r#move
            };
            let transfer =
                super::options::transfer_params(defaults, item.kind == "move", &item.options);

            let request = fist_copy::JobRequest {
                kind: fist_copy::JobKind::Transfer(transfer),
                source: source.to_path_buf(),
                dest: PathBuf::from(&item.data),
            };
            let desc = format!("{}: {}", item.kind, item.display());
            TASKS::spawn_blocking(desc, move || {
                match super::scheduler().submit(request) {
                    Ok(handle) => {
                        // the status atomics are shared with the stored row,
                        // so the watcher discovers this task by id
                        item.status.set_task_id(handle.id);
                        super::ensure_watcher();
                    }
                    Err(e) => {
                        log::error!("Transfer submit failed for {item:?}: {e}");
                        item.status.state.store(QueueItemState::CompleteErr);
                        let display =
                            short_display(item.src.first().expect("single source checked"));
                        TOAST::push(ToastStyle::Error, "Failed", [display]);
                        TOAST::notice(ToastStyle::Error, e.to_string());
                    }
                }
            });
            // completion (toasts + action history) is handled by the pump
        }
        // any other kind is a menu action key
        script => {
            let command = match MENU_ACTIONS.get().and_then(|m| m.get(script)) {
                Some(action) => action.command.clone(),
                None => {
                    log::error!("No menu action for queue kind {script:?}: {item:?}");
                    item.status.state.store(QueueItemState::CompleteErr);
                    TOAST::notice(
                        ToastStyle::Error,
                        format!("No menu action for kind {script}"),
                    );
                    return;
                }
            };
            item.status.progress.store(0, Ordering::Relaxed);
            let desc = format!("{}: {}", item.kind, item.display());
            TASKS::spawn_blocking(desc, move || {
                let result = load_script(&command, Some(actions_dir()))
                    .ok_or_else(|| anyhow::anyhow!("failed to load script"))
                    .and_then(|s| {
                        execute(
                            &s,
                            &item.src,
                            &item.data.to_string_lossy(),
                            nav.as_ref(),
                            Some(&item.options),
                            Some(&item.status.progress),
                            false,
                        )
                        .map(|_| ())
                        .map_err(anyhow::Error::msg)
                    });
                finish_inline(item, result.map_err(|e| e.to_string()));
            });
        }
    }
}

// todo: this makes sense but maybe has too many cases to be intuitive, at least needs documentation
/// Whether `dest` names the source itself (cut/copy-and-paste in place).
pub(crate) fn is_identity_transfer(
    item: &QueueItem,
    dest: &std::path::Path,
) -> bool {
    item.src
        .first()
        .is_some_and(|p| p.as_os_str() == dest.as_os_str())
}

/// Resolves a transfer's concrete destination: `data` names the target path
/// when it names a file, else the directory to paste the source into (empty
/// `data`, or one ending in a separator). It is resolved against `nav`, or
/// the process cwd when there is none. Empty `data` without `nav` cannot be
/// resolved, so the row stays pending.
pub(crate) fn transfer_dest(
    item: &QueueItem,
    nav: Option<&AbsPath>,
) -> Option<PathBuf> {
    if item.data.is_empty() && nav.is_none() {
        return None;
    }
    let base = nav.map_or(Path::new(""), |nav| nav.as_path());
    Some(crate::utils::path::desired_path(
        &item.src[0],
        &item.data,
        base,
    ))
}

/// Blocking tail shared by kinds that finish on their own terms (symlink,
/// scripts): resolves terminal state and records history.
fn finish_inline(
    item: QueueItem,
    result: Result<(), String>,
) {
    match result {
        Ok(()) => {
            super::pump::maybe_bump_dest(&item);
            item.status.state.store(QueueItemState::CompleteOk);
            QUEUE_ACTION_HISTORY.lock().unwrap().push(item);
        }
        Err(e) => {
            log::error!("Queue task error for {item:?}: {e}");
            item.status.state.store(QueueItemState::CompleteErr);
        }
    }
}

impl QUEUE {
    pub fn check_validity() {
        let pending: Vec<_> = {
            let state = QUEUE_STATE.lock().unwrap();
            state
                .shared
                .iter()
                .filter(|item| item.status.state.is_pending())
                .map(|item| (item.status.clone(), item.src.clone()))
                .collect()
        };
        if pending.is_empty() {
            return;
        }
        TASKS::spawn_blocking("queue check validity", move || {
            for (status, src) in pending {
                if !src.iter().all(|p| p.exists()) {
                    let _ = status
                        .state
                        .compare_exchange(QueueItemState::Pending, QueueItemState::PendingErr);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::state::GLOBAL;
    use tempfile::tempdir;

    /// Queue tests share the process-global [`QUEUE_STATE`]; tokio runs
    /// them in parallel, and dispatch/clear are index- and state-sensitive,
    /// so they are serialized explicitly.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn wait_terminal(
        watch: &QueueItemStatus,
        secs: u64,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        while !watch.state.is_complete() {
            assert!(
                std::time::Instant::now() < deadline,
                "queue task did not finish in time"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[tokio::test]
    async fn test_perform_copy_and_symlink() {
        let _guard = SERIAL.lock().unwrap();
        GLOBAL::init_test_senders();
        let dir = tempdir().unwrap();
        let src_dir = dir.path().join("src_folder");
        std::fs::create_dir(&src_dir).unwrap();
        std::fs::write(src_dir.join("file.txt"), "hello").unwrap();

        let dst_dir = dir.path().join("dst_parent");
        std::fs::create_dir(&dst_dir).unwrap();

        // 1. Copy directory (async via fist-copy engine: poll for completion)
        let dst_folder = dst_dir.join("src_folder");
        let item = QueueItem {
            kind: "copy".into(),
            src: vec![AbsPath::new_unchecked(&src_dir)],
            data: dst_folder.as_os_str().to_owned(),
            status: QueueItemStatus::new(&src_dir),
            options: Default::default(),
        };
        // the unified watcher resolves tasks through rows in the shared
        // queue, mirroring the production dispatch path
        QUEUE_STATE.lock().unwrap().shared.push(item.clone());
        let watch = item.status.clone();
        perform(item, Some(AbsPath::new_unchecked(&dst_dir)));
        wait_terminal(&watch, 30);
        assert_eq!(watch.state.load(), QueueItemState::CompleteOk);
        assert!(dst_folder.exists(), "dst_folder should exist after copy");
        assert!(
            dst_folder.join("file.txt").exists(),
            "file.txt should exist inside copied dst_folder"
        );

        // 2. Symlink
        let symlink_target = dst_dir.join("symlink_folder");
        let sym_item = QueueItem {
            kind: "symlink".into(),
            src: vec![AbsPath::new_unchecked(&src_dir)],
            data: symlink_target.as_os_str().to_owned(),
            status: QueueItemStatus::new(&src_dir),
            options: Default::default(),
        };
        QUEUE_STATE.lock().unwrap().shared.push(sym_item.clone());
        let watch = sym_item.status.clone();
        perform(sym_item, Some(AbsPath::new_unchecked(&dst_dir)));
        wait_terminal(&watch, 30);
        assert_eq!(watch.state.load(), QueueItemState::CompleteOk);
        assert!(symlink_target.exists(), "symlink_folder should exist");

        // remove only our rows: sibling tests own theirs
        QUEUE_STATE.lock().unwrap().shared.clear();
    }

    /// A destination typed with a trailing separator names a directory to
    /// paste into, so the source file name is appended (the directory itself
    /// is created by the engine when missing).
    #[test]
    fn trailing_separator_destination_pastes_into_directory() {
        let src = PathBuf::from("/tmp/src/source.toml");
        let item = QueueItem {
            kind: "copy".into(),
            src: vec![AbsPath::new_unchecked(&src)],
            data: "../a/".into(),
            status: QueueItemStatus::new(&src),
            options: Default::default(),
        };
        let nav = AbsPath::new_unchecked("/tmp/nav");
        assert_eq!(
            transfer_dest(&item, Some(&nav)),
            Some(PathBuf::from("/tmp/a/source.toml"))
        );
    }

    /// Extraction rows are created started, run on the engine, and
    /// finalized by the pump watcher into CompleteOk with the payload
    /// materialized under the given destination.
    #[test]
    fn extract_row_runs_to_completion() {
        let _guard = SERIAL.lock().unwrap();
        GLOBAL::init_test_senders();
        if !std::process::Command::new("tar")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return;
        }
        let dir = tempdir().unwrap();
        let src_dir = dir.path().join("xsrc");
        std::fs::create_dir_all(src_dir.join("nested")).unwrap();
        std::fs::write(src_dir.join("hello.txt"), "hello").unwrap();
        std::fs::write(src_dir.join("nested/data.txt"), "data").unwrap();
        let archive = dir.path().join("a.tar");
        let out = std::process::Command::new("tar")
            .args(["-cf"])
            .arg(&archive)
            .arg("-C")
            .arg(&src_dir)
            .args(["."])
            .output()
            .unwrap();
        assert!(out.status.success(), "tar fixture failed");

        let dest = dir.path().join("workdir");
        std::fs::create_dir_all(&dest).unwrap();
        let status =
            QUEUE::start_extract(AbsPath::new_unchecked(archive.clone()), Some(dest.clone()))
                .expect("engine submission");

        wait_terminal(&status, 30);
        assert_eq!(status.state.load(), QueueItemState::CompleteOk);
        assert!(dest.join("hello.txt").exists());
        assert!(dest.join("nested/data.txt").exists());
    }

    fn create_tar_gz(
        dir: &Path,
        archive_name: &str,
    ) -> Option<PathBuf> {
        if !std::process::Command::new("tar")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return None;
        }
        let src_dir = dir.join("xsrc");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("hello.txt"), "hello").unwrap();
        let archive = dir.join(archive_name);
        let out = std::process::Command::new("tar")
            .args(["-czf"])
            .arg(&archive)
            .arg("-C")
            .arg(&src_dir)
            .args(["."])
            .output()
            .unwrap();
        assert!(out.status.success(), "tar fixture failed");
        Some(archive)
    }

    #[tokio::test]
    async fn start_extract_without_dest_uses_extensionless_unique_dir() {
        let _guard = SERIAL.lock().unwrap();
        GLOBAL::init_test_senders();
        let dir = tempdir().unwrap();
        let Some(archive) = create_tar_gz(dir.path(), "bundle.v1.tar.gz") else {
            return;
        };

        // first extraction lands in <parent>/bundle (all extensions stripped)
        let status1 = QUEUE::start_extract(AbsPath::new_unchecked(archive.clone()), None)
            .expect("engine submission");
        wait_terminal(&status1, 30);
        assert_eq!(status1.state.load(), QueueItemState::CompleteOk);
        assert!(dir.path().join("bundle/hello.txt").exists());

        // collision claims the next unique suffix (`bundle_1`)
        let status2 = QUEUE::start_extract(AbsPath::new_unchecked(archive.clone()), None)
            .expect("engine submission");
        wait_terminal(&status2, 30);
        assert_eq!(status2.state.load(), QueueItemState::CompleteOk);
        assert!(dir.path().join("bundle_1/hello.txt").exists());
    }

    #[tokio::test]
    async fn queued_extract_dispatches_to_unique_dir() {
        let _guard = SERIAL.lock().unwrap();
        GLOBAL::init_test_senders();
        let dir = tempdir().unwrap();
        let Some(archive) = create_tar_gz(dir.path(), "queued.tar.gz") else {
            return;
        };

        let out_dir = dir.path().join("target_nav");
        std::fs::create_dir_all(&out_dir).unwrap();
        let nav = AbsPath::new_unchecked(&out_dir);

        QUEUE::enqueue("extract".into(), vec![AbsPath::new_unchecked(&archive)]);
        assert_eq!(
            QUEUE::select(&QueueSelector::Kind("extract".into()), None),
            SelectorResult::MissingDestination
        );
        let SelectorResult::Ready(indices) =
            QUEUE::select(&QueueSelector::Kind("extract".into()), Some(&nav))
        else {
            panic!("queued extract row should be selectable with nav_cwd");
        };
        QUEUE::dispatch(indices, Some(nav));

        let watch = QUEUE_STATE
            .lock()
            .unwrap()
            .shared
            .iter()
            .find(|i| {
                i.kind == "extract"
                    && i.src
                        .first()
                        .is_some_and(|p| p.as_os_str() == archive.as_os_str())
            })
            .expect("extract row present")
            .status
            .clone();
        wait_terminal(&watch, 30);
        assert_eq!(watch.state.load(), QueueItemState::CompleteOk);
        assert!(out_dir.join("queued/hello.txt").exists());

        QUEUE_STATE.lock().unwrap().shared.retain(|i| {
            !(i.kind == "extract"
                && i.src
                    .first()
                    .is_some_and(|p| p.as_os_str() == archive.as_os_str()))
        });
    }

    /// Exercises the production dispatch path end to end: a pending row in
    /// the shared queue is executed via [`QUEUE::dispatch`] and finalized
    /// by the watcher.
    #[tokio::test]
    async fn dispatched_copy_runs_to_completion() {
        let _guard = SERIAL.lock().unwrap();
        GLOBAL::init_test_senders();
        let dir = tempdir().unwrap();
        let src_dir = dir.path().join("disp_src");
        std::fs::create_dir(&src_dir).unwrap();
        std::fs::write(src_dir.join("file.txt"), "hello").unwrap();
        let dst_dir = dir.path().join("disp_dst_parent");
        std::fs::create_dir(&dst_dir).unwrap();

        let index = {
            let mut state = QUEUE_STATE.lock().unwrap();
            state.shared.push(QueueItem {
                kind: "copy".into(),
                src: vec![AbsPath::new_unchecked(&src_dir)],
                data: Default::default(),
                status: QueueItemStatus::new(&src_dir),
                options: Default::default(),
            });
            state.shared.len() - 1
        };
        QUEUE::dispatch(vec![index], Some(AbsPath::new_unchecked(&dst_dir)));

        // resolve OUR row by source: sibling tests push rows concurrently,
        // so a fixed index can point at someone else's
        let watch = loop {
            if let Some(item) = QUEUE_STATE.lock().unwrap().shared.iter().find(|i| {
                i.kind == "copy"
                    && i.src
                        .first()
                        .is_some_and(|p| p.as_os_str() == src_dir.as_os_str())
            }) {
                break item.status.clone();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        wait_terminal(&watch, 30);
        assert_eq!(watch.state.load(), QueueItemState::CompleteOk);
        assert!(
            dst_dir.join("disp_src").join("file.txt").exists(),
            "dispatched copy should land under the nav directory"
        );

        // remove only our row: sibling tests own theirs
        QUEUE_STATE.lock().unwrap().shared.retain(|i| {
            !(i.kind == "copy"
                && i.src
                    .first()
                    .is_some_and(|p| p.as_os_str() == src_dir.as_os_str()))
        });
    }

    /// Dispatch-rejected rows (`PendingErr`) clear together with pending
    /// ones: a bulk clear must not leave them behind as permanent zombies.
    #[test]
    fn clear_selected_removes_pending_err_rows() {
        let _guard = SERIAL.lock().unwrap();
        let dir = tempdir().unwrap();
        let src = dir.path().join("clr_src.txt");
        std::fs::write(&src, b"x").unwrap();

        let mk = |kind: &str| QueueItem {
            kind: kind.into(),
            src: vec![AbsPath::new_unchecked(&src)],
            data: Default::default(),
            status: QueueItemStatus::new(&src),
            options: Default::default(),
        };

        {
            let mut state = QUEUE_STATE.lock().unwrap();
            state.shared.push(mk("copy"));
            let rejected = mk("move");
            rejected.status.state.store(QueueItemState::PendingErr);
            state.shared.push(rejected);
        }

        assert!(QUEUE::clear_selected(&QueueSelector::All));
        let state = QUEUE_STATE.lock().unwrap();
        assert!(
            !state.shared.iter().any(|i| i
                .src
                .first()
                .is_some_and(|p| p.as_os_str() == src.as_os_str())),
            "pending and PendingErr rows must both be gone"
        );
    }
}
