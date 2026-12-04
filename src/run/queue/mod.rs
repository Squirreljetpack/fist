//! Queue state, types, and operations.
//!
//! Defines the core types ([`QueueItem`], [`QueueState`], [`QueueSelector`],
//! [`QueueScope`]) and the [`QUEUE`] namespace struct that exposes all queue
//! operations: enqueueing, per-scope CRUD, selector-based dispatch, and clearing.
//! The two module-level statics [`QUEUE_STATE`] and [`QUEUE_ACTION_HISTORY`]
//! are the sole owners of live queue data.

mod execute;
pub mod options;
pub mod pump;
mod status;
pub use status::*;

pub use pump::{
    PUMP_CONFIG, PumpConfig, ensure_watcher, maybe_bump_dest, scheduler, shutdown, task_log,
};

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use cba::bath::PathExt;
use cba::blaim::{ClaimPolicy, reserve_dir_all};
use cba::vecmap::VecMap;
use matchmaker::nucleo::Span;

use crate::{
    abspath::AbsPath,
    cli::paths::__home,
    run::{
        FsView,
        item::short_display,
        state::{STACK, TASKS, TOAST, ToastStyle, menu_actions},
    },
    ui::OverlayId,
};

/// The kind of a queued operation: a builtin (`copy`, `move`, `symlink`,
/// `extract`, `none`) or a custom menu-action key.
pub type QueueKind = String;

/// The builtin queue kinds, enqueued one row per path.
pub const BUILTIN_KINDS: [&str; 5] = ["copy", "move", "symlink", "extract", "none"];

/// The builtin queue kinds that require a destination to execute.
pub const DEST_KINDS: [&str; 4] = ["copy", "move", "symlink", "extract"];

/// Selector over queued operations used by `ExecuteQueue`/`ClearQueue`.
/// Parsing is ASCII case-insensitive for the reserved spellings; any other
/// value (including the empty string) is a custom [`QueueKind`].
#[derive(Debug, Clone, PartialEq, Eq, strum::EnumString, strum::Display)]
#[strum(ascii_case_insensitive)]
pub enum QueueSelector {
    /// Every queue kind.
    All,
    /// The builtin transfer kinds (`copy`, `move`, `symlink`).
    Builtins,
    /// The first pending row.
    First,
    /// The last pending row.
    Last,
    /// A specific queue kind.
    #[strum(default, to_string = "{0}")]
    Kind(QueueKind),
}

impl QueueSelector {
    /// Returns the custom or builtin kind string if this is `QueueSelector::Kind`.
    pub fn as_kind(&self) -> Option<&str> {
        match self {
            Self::Kind(k) => Some(k.as_str()),
            _ => None,
        }
    }
}

/// Whether a string is a valid queue category (non-empty and not a reserved selector keyword).
pub fn is_valid_queue_kind(kind: &str) -> bool {
    !kind.is_empty() && matches!(kind.parse::<QueueSelector>(), Ok(QueueSelector::Kind(_)))
}

/// Shared validation function for runtime execution and `fs :tool check`.
pub fn validate_queue_kind(
    kind: &str,
    actions: Option<&crate::menu::MenuActions>,
) -> Result<(), String> {
    if !is_valid_queue_kind(kind) {
        return Err(format!("Unknown queue kind: {kind}"));
    }
    if BUILTIN_KINDS.contains(&kind) {
        return Ok(());
    }
    match actions.map(|acts| acts.resolve(kind)) {
        Some(Ok(_)) => Ok(()),
        Some(Err(crate::menu::ActionResolveError::Ambiguous(matches))) => Err(format!(
            "Ambiguous queue kind {kind:?}; matches: {}",
            matches.join(", ")
        )),
        Some(Err(crate::menu::ActionResolveError::NotFound)) | None => {
            Err(format!("Unknown queue kind: {kind}"))
        }
    }
}

/// Outcome of matching a selector against the pending shared rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectorResult {
    /// No pending rows match.
    NoItems,
    /// Matching rows exist but destination-requiring ones cannot execute.
    MissingDestination,
    /// The concrete shared indices ready to execute.
    Ready(Vec<usize>),
}

#[derive(Debug, Clone)]
pub struct QueueItem {
    pub kind: QueueKind,
    pub src: Vec<AbsPath>,
    pub status: QueueItemStatus,
    /// Task input: destination hint for transfers, script destination for
    /// custom kinds. Never mutated after enqueue.
    pub data: OsString,
    /// Per-row option **overrides** (key → value). The effective value is
    /// this or the spec's `default`; rows never store defaults eagerly.
    pub options: VecMap<String, String>,
}

impl QueueItem {
    pub fn new(
        kind: QueueKind,
        src: AbsPath,
    ) -> Self {
        Self {
            kind,
            status: QueueItemStatus::new(),
            src: vec![src],
            data: Default::default(),
            options: VecMap::new(),
        }
    }

    /// One path → its short display; multiple paths → "[n items]"; none → empty.
    pub fn display(&self) -> String {
        match self.src.len() {
            0 => String::new(),
            1 => self.src[0].display_short(__home()),
            n => format!("[{n} items]"),
        }
    }
}

// -------- GLOBAL ---------

/// The shared queue state.
pub struct QueueState {
    /// Items added under a queue kind (`copy`/`move`/`symlink` builtins, or a
    /// custom kind which executes as a lua script — see [`QueueItem::execute`]).
    pub shared: Vec<QueueItem>,
    /// Not implemented anywhere — kept inert as specified by STASHPANE.md.
    pub revert: Vec<(usize, PathBuf)>,
    /// Currently inert — nothing consumes it.
    pub mode: usize,
}

impl QueueState {
    pub const fn new() -> Self {
        Self {
            shared: Vec::new(),
            revert: Vec::new(),
            mode: 0,
        }
    }

    /// The underlying shared indices visible under the given kind filter.
    pub fn visible_indices(
        &self,
        kind: Option<&str>,
    ) -> Vec<usize> {
        self.shared
            .iter()
            .enumerate()
            .filter(|(_, item)| kind.is_none_or(|k| item.kind == k))
            .map(|(i, _)| i)
            .collect()
    }

    /// The screen position of a queue item row under the given kind filter.
    pub fn visible_position_of(
        &self,
        kind: Option<&str>,
        row: usize,
    ) -> Option<usize> {
        self.visible_indices(kind)
            .into_iter()
            .position(|idx| idx == row)
    }

    /// Cycle the kind filter (+1 / -1) through `[None, distinct kinds...]` with wrapping.
    pub fn next_kind(
        &self,
        current: Option<&str>,
        delta: i32,
    ) -> Option<String> {
        let mut kinds: Vec<&str> = Vec::new();
        for item in &self.shared {
            if !kinds.contains(&item.kind.as_str()) {
                kinds.push(item.kind.as_str());
            }
        }
        let total = kinds.len() + 1;
        if total < 2 {
            return None;
        }
        let pos = match current {
            None => 0,
            Some(c) => kinds
                .iter()
                .position(|&k| k == c)
                .map(|i| i + 1)
                .unwrap_or(0),
        };
        let next_pos = (pos as i32 + delta).rem_euclid(total as i32) as usize;
        if next_pos == 0 {
            None
        } else {
            Some(kinds[next_pos - 1].to_string())
        }
    }
}

pub static QUEUE_STATE: Mutex<QueueState> = Mutex::new(QueueState::new());

pub static QUEUE_ACTION_HISTORY: Mutex<Vec<QueueItem>> = Mutex::new(Vec::new());

/// Tests that write to the process-global [`QUEUE_STATE`] serialize on this so
/// row indices observed elsewhere stay stable across modules.
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

/// Which list an overlay operation targets: the shared items or the
/// pending files of the current app view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueScope {
    Shared,
    Apps,
}

/// `ShowQueue` dispatches on this: the shared queue overlay or the app view.
pub fn show_queue_variant() -> OverlayId {
    if STACK::in_app() {
        OverlayId::App
    } else {
        OverlayId::Queue
    }
}

/// Fill row sizes from the blocking pool. Rows are created under the queue
/// lock, so the probe is a stat the enqueuer must hand off: a `stat` on a slow
/// mount would stall the UI along with every other reader of the queue.
fn probe_sizes(probes: Vec<(QueueItemStatus, AbsPath)>) {
    if probes.is_empty() {
        return;
    }
    TASKS::spawn_blocking("queue item sizes", move || {
        for (status, path) in probes {
            status.set_size(row_size(&path));
        }
    });
}

/// A row's input size: a file's length, or `None` for a directory — its
/// `st_size` says nothing about content, and the real total arrives with the
/// engine's first progress report — and for a path that cannot be stat'ed.
fn row_size(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()
        .filter(|meta| !meta.is_dir())
        .map(|meta| meta.len())
}

/// Reserve `<parent>/<basename_without_extensions>` with the default
/// unique-suffix claim policy (`foo`, `foo_1`, ...), matching `copy`/`move`.
/// Defaults `parent` to `source`'s parent when `None`.
fn reserve_extract_dest(
    source: &AbsPath,
    parent: Option<&Path>,
) -> Result<PathBuf, String> {
    let Some(prefix) = source.file_prefix().filter(|s| !s.is_empty()) else {
        return Err(format!("no directory name for {}", source.display()));
    };
    let parent = parent
        .or_else(|| source.parent())
        .unwrap_or_else(|| Path::new(""));
    let desired = parent.join(prefix);
    let claim = reserve_dir_all(&desired, ClaimPolicy::default())
        .map_err(|e| format!("cannot reserve {}: {e}", desired.display()))?;
    claim
        .into_path()
        .ok_or_else(|| format!("cannot reserve {}", desired.display()))
}

fn update_row_dest(
    status: &QueueItemStatus,
    dest: &Path,
) {
    let mut state = QUEUE_STATE.lock().unwrap();
    if let Some(item) = state
        .shared
        .iter_mut()
        .find(|i| Arc::ptr_eq(&i.status.progress, &status.progress))
    {
        item.data = dest.as_os_str().to_owned();
    }
}

/// Prepare `dest` (creating it if given, or reserving a unique folder under
/// `dest_parent` / `source.parent()` matching the archive's extensionless
/// basename when `None`) and submit the extraction job on the blocking pool.
pub(super) fn spawn_extract_submit(
    source: AbsPath,
    dest: Option<PathBuf>,
    dest_parent: Option<AbsPath>,
    task_status: QueueItemStatus,
) {
    TASKS::spawn_blocking("queue extract submit", move || {
        let dest_result = match dest {
            Some(dest) => std::fs::create_dir_all(&dest)
                .map(|()| (dest, false))
                .map_err(|e| e.to_string()),
            None => reserve_extract_dest(&source, dest_parent.as_deref().map(PathBuf::as_path))
                .map(|reserved| {
                    update_row_dest(&task_status, &reserved);
                    (reserved, true)
                }),
        };
        let (dest, reserved_ours) = match dest_result {
            Ok(pair) => pair,
            Err(e) => {
                log::error!("Extraction dest failed for {}: {e}", source.display());
                task_status.state.store(QueueItemState::CompleteErr);
                TOAST::push(
                    ToastStyle::Error,
                    "Failed to extract",
                    [short_display(&source, None)],
                );
                TOAST::notice(ToastStyle::Error, e);
                return;
            }
        };

        let request = fist_copy::JobRequest {
            kind: fist_copy::JobKind::Extract(fist_copy::ExtractParams),
            source: source.as_os_str().to_owned().into(),
            dest: dest.clone(),
        };
        match scheduler().submit(request) {
            Ok(handle) => {
                task_status.set_task_id(handle.id);
                ensure_watcher();
            }
            Err(e) => {
                if reserved_ours {
                    let _ = std::fs::remove_dir(&dest);
                }
                log::error!("Extraction submit failed for {}: {e}", source.display());
                task_status.state.store(QueueItemState::CompleteErr);
            }
        }
    });
}
fn remove_pending_single(
    shared: &mut Vec<QueueItem>,
    kind: &str,
    path: &AbsPath,
) {
    if let Some(i) = shared.iter().position(|s| {
        s.src.len() == 1
            && s.src[0] == *path
            && s.kind == kind
            && s.status.state.load() == QueueItemState::Pending
    }) {
        shared.remove(i);
    }
}

pub struct QUEUE;

impl QUEUE {
    // ------------- insert --------------

    /// Enqueues an extraction of `source` into `dest` and starts it
    /// immediately: extraction rows started here have no pending phase, so they
    /// bypass [`QUEUE::enqueue`] and the dispatch-time destination resolution.
    /// When `dest` is `None`, extracts into a unique sibling folder named after
    /// the archive without extensions, reserved with the default suffix policy.
    ///
    /// The engine submits on the blocking pool (submission stats the source), so
    /// a rejected submission lands as a terminal [`QueueItemState::CompleteErr`]
    /// row instead of a synchronous error. Returns the row's status for
    /// out-of-band observation (the id it carries drives cancellation and the
    /// unified watcher).
    pub fn start_extract(
        source: AbsPath,
        dest: Option<PathBuf>,
    ) -> QueueItemStatus {
        let status = QueueItemStatus::new();
        status.state.store(QueueItemState::Started);
        let initial_data = dest
            .as_deref()
            .map(|d| d.as_os_str().to_owned())
            .unwrap_or_default();
        QUEUE_STATE.lock().unwrap().shared.push(QueueItem {
            kind: "extract".into(),
            status: status.clone(),
            src: vec![source.clone()],
            data: initial_data,
            options: VecMap::new(),
        });
        probe_sizes(vec![(status.clone(), source.clone())]);

        spawn_extract_submit(source, dest, None, status.clone());
        status
    }

    /// Enqueue `paths` into the shared queue under `kind`. Builtin kinds
    /// add one row per path, replacing a pending row with the same source
    /// and kind (moved to the tail); custom menu kinds add one multi-path
    /// row.
    pub fn enqueue(
        kind: QueueKind,
        paths: Vec<AbsPath>,
    ) {
        debug_assert!(
            is_valid_queue_kind(&kind),
            "enqueue kinds must parse as an ordinary queue kind, got {kind:?}"
        );
        if paths.is_empty() {
            return;
        }
        let mut probes: Vec<(QueueItemStatus, AbsPath)> = Vec::new();
        {
            let mut state = QUEUE_STATE.lock().unwrap();
            if BUILTIN_KINDS.contains(&kind.as_str()) {
                for path in paths {
                    remove_pending_single(&mut state.shared, &kind, &path);
                    let item = QueueItem::new(kind.clone(), path);
                    probes.push((item.status.clone(), item.src[0].clone()));
                    state.shared.push(item);
                }
            } else {
                let item = QueueItem {
                    kind,
                    status: QueueItemStatus::new(),
                    src: paths,
                    data: Default::default(),
                    options: VecMap::new(),
                };
                probes.push((item.status.clone(), item.src[0].clone()));
                state.shared.push(item);
            }
        }
        probe_sizes(probes);
    }

    /// Enqueue a single builtin row for `path` with explicit destination `data`,
    /// replacing any pending single-source row of the same source and kind.
    pub fn enqueue_with_data(
        kind: QueueKind,
        path: AbsPath,
        data: OsString,
    ) {
        debug_assert!(
            BUILTIN_KINDS.contains(&kind.as_str()),
            "enqueue_with_data expects a builtin queue kind, got {kind:?}"
        );
        let status = {
            let mut state = QUEUE_STATE.lock().unwrap();
            remove_pending_single(&mut state.shared, &kind, &path);
            let mut item = QueueItem::new(kind, path.clone());
            item.data = data;
            let status = item.status.clone();
            state.shared.push(item);
            status
        };
        probe_sizes(vec![(status, path)]);
    }

    /// Enqueue one row holding every path in `paths` under `kind`, returning
    /// the row's index in the shared queue. Used by the menu strategies that
    /// act on the selection as a single unit.
    pub fn enqueue_one(
        kind: QueueKind,
        paths: Vec<AbsPath>,
    ) -> Option<usize> {
        debug_assert!(
            is_valid_queue_kind(&kind),
            "enqueue kinds must parse as an ordinary queue kind, got {kind:?}"
        );
        if paths.is_empty() {
            return None;
        }
        let (index, probe) = {
            let mut state = QUEUE_STATE.lock().unwrap();
            let item = QueueItem {
                kind,
                status: QueueItemStatus::new(),
                src: paths,
                data: Default::default(),
                options: VecMap::new(),
            };
            let index = state.shared.len();
            let probe = (item.status.clone(), item.src[0].clone());
            state.shared.push(item);
            (index, probe)
        };
        probe_sizes(vec![probe]);
        Some(index)
    }

    // ------------- scope ops --------------

    pub fn scope_len(scope: QueueScope) -> usize {
        match scope {
            QueueScope::Shared => QUEUE_STATE.lock().unwrap().shared.len(),
            QueueScope::Apps => STACK::with_current(|p| match p {
                FsView::Apps { pending, .. } => pending.len(),
                _ => 0,
            }),
        }
    }

    /// The number of shared rows currently executing: the count
    /// session-ending accepts confirm against.
    pub fn started_len() -> usize {
        QUEUE_STATE
            .lock()
            .unwrap()
            .shared
            .iter()
            .filter(|item| item.status.state.is_started())
            .count()
    }

    /// `(src, destination)` for the entry at `index`; app entries have no destination.
    pub fn scope_get(
        scope: QueueScope,
        index: usize,
    ) -> Option<(Vec<AbsPath>, OsString)> {
        match scope {
            QueueScope::Shared => QUEUE_STATE
                .lock()
                .unwrap()
                .shared
                .get(index)
                .map(|item| (item.src.clone(), item.data.clone())),
            QueueScope::Apps => STACK::with_current(|p| match p {
                FsView::Apps { pending, .. } => pending
                    .get(index)
                    .cloned()
                    .map(|p| (vec![p], OsString::new())),
                _ => None,
            }),
        }
    }

    /// The kind of the shared row at `index`, used to pick its option specs.
    /// App rows carry no kind, so this is always `None` for the app view.
    pub fn scope_kind(
        scope: QueueScope,
        index: usize,
    ) -> Option<QueueKind> {
        match scope {
            QueueScope::Shared => QUEUE_STATE
                .lock()
                .unwrap()
                .shared
                .get(index)
                .map(|item| item.kind.clone()),
            QueueScope::Apps => None,
        }
    }

    /// Snapshot of the row's option overrides, or `None` when the row does
    /// not exist (or `scope` is not the shared queue).
    pub fn scope_options(
        scope: QueueScope,
        index: usize,
    ) -> Option<VecMap<String, String>> {
        match scope {
            QueueScope::Shared => QUEUE_STATE
                .lock()
                .unwrap()
                .shared
                .get(index)
                .map(|item| item.options.clone()),
            QueueScope::Apps => None,
        }
    }

    /// Set (`Some`) or clear (`None`) one option override on the row.
    /// Returns `false` if the row does not exist, is not in the shared queue,
    /// or is already in progress.
    pub fn set_option(
        scope: QueueScope,
        index: usize,
        key: &str,
        value: Option<String>,
    ) -> bool {
        if let QueueScope::Shared = scope
            && let Some(item) = QUEUE_STATE.lock().unwrap().shared.get_mut(index)
            && !item.status.state.is_started()
        {
            match value {
                Some(v) => {
                    item.options.insert(key.to_string(), v);
                }
                None => {
                    item.options.remove(key);
                }
            }
            return true;
        }
        false
    }

    /// Whether the entry at `index` may have its source or destination
    /// edited. Rows currently executing are excluded: engine tasks and
    /// extraction bookkeeping read those fields while the task runs.
    pub fn scope_row_editable(
        scope: QueueScope,
        index: usize,
    ) -> bool {
        match scope {
            QueueScope::Shared => QUEUE_STATE
                .lock()
                .unwrap()
                .shared
                .get(index)
                .is_some_and(|item| !item.status.state.is_started()),
            QueueScope::Apps => true,
        }
    }

    /// Update the entry at `index`. App entries only take the path.
    pub fn scope_update(
        scope: QueueScope,
        index: usize,
        path: Option<AbsPath>,
        to: Option<OsString>,
    ) {
        match scope {
            QueueScope::Shared => {
                let mut state = QUEUE_STATE.lock().unwrap();
                if let Some(item) = state.shared.get_mut(index)
                    && !item.status.state.is_started()
                {
                    if let Some(p) = path {
                        item.src = vec![p];
                    }
                    if let Some(t) = to {
                        item.data = t;
                    }
                }
            }
            QueueScope::Apps => {
                if let Some(p) = path {
                    STACK::with_current_mut(|view| {
                        if let FsView::Apps { pending, .. } = view
                            && let Some(slot) = pending.get_mut(index)
                        {
                            *slot = p;
                        }
                    });
                }
            }
        }
    }

    pub fn scope_swap(
        scope: QueueScope,
        i: usize,
        j: usize,
    ) {
        match scope {
            QueueScope::Shared => QUEUE_STATE.lock().unwrap().shared.swap(i, j),
            QueueScope::Apps => STACK::with_current_mut(|view| {
                if let FsView::Apps { pending, .. } = view
                    && i < pending.len()
                    && j < pending.len()
                {
                    pending.swap(i, j);
                }
            }),
        }
    }

    pub fn scope_remove(
        scope: QueueScope,
        index: usize,
    ) {
        match scope {
            QueueScope::Shared => {
                let mut state = QUEUE_STATE.lock().unwrap();
                if index < state.shared.len() {
                    state.shared.remove(index);
                }
            }
            QueueScope::Apps => STACK::with_current_mut(|view| {
                if let FsView::Apps { pending, .. } = view
                    && index < pending.len()
                {
                    pending.remove(index);
                }
            }),
        }
    }

    /// Handle a delete request on the row at `index`. App rows are plain
    /// paths and always removed. An ongoing shared row is canceled instead:
    /// engine-backed transfers stop through their task's cancellation token
    /// (the pump watcher then finalizes the row), while kinds without an
    /// in-flight engine task (lua menu actions) cannot be canceled and only
    /// report failure as a toast. Rows that already stopped are removed.
    pub fn cancel_or_remove(
        scope: QueueScope,
        index: usize,
    ) {
        let snapshot = {
            let state = QUEUE_STATE.lock().unwrap();
            state.shared.get(index).map(|item| {
                (
                    item.status.state.load(),
                    item.kind.clone(),
                    item.display(),
                    item.status.task_id(),
                )
            })
        };
        match (scope, snapshot) {
            (QueueScope::Apps, _) => Self::scope_remove(scope, index),
            (QueueScope::Shared, None) => {}
            (QueueScope::Shared, Some((QueueItemState::Started, _, _, Some(id)))) => {
                scheduler().cancel(id);
            }
            (QueueScope::Shared, Some((QueueItemState::Started, kind, display, None))) => {
                log::warn!("cannot cancel running {kind} task: {display}");
                TOAST::push(
                    ToastStyle::Error,
                    "Failed to cancel",
                    [Span::raw(format!("{kind}: {display}"))],
                );
            }
            (QueueScope::Shared, Some(_)) => Self::scope_remove(QueueScope::Shared, index),
        }
    }

    // ------------ execute -----------------

    /// Whether a pending row cannot execute because its destination is
    /// missing given the effective navigation directory. Builtin kinds infer
    /// an empty destination from it; custom `requires_dest` kinds do not.
    fn dest_missing(
        item: &QueueItem,
        nav_cwd: Option<&AbsPath>,
    ) -> bool {
        if !item.data.is_empty() {
            return false;
        }
        match item.kind.as_str() {
            kind if DEST_KINDS.contains(&kind) => nav_cwd.is_none(),
            "none" => false,
            custom => menu_actions()
                .get(custom)
                .is_some_and(|action| action.requires_dest),
        }
    }

    /// Match `selector` against the pending shared rows.
    ///
    /// `All` and `Builtins` silently skip rows whose destination is missing;
    /// an exact kind and `First`/`Last` report
    /// [`SelectorResult::MissingDestination`] when their selected work
    /// cannot execute.
    pub fn select(
        selector: &QueueSelector,
        nav_cwd: Option<&AbsPath>,
    ) -> SelectorResult {
        let state = QUEUE_STATE.lock().unwrap();
        let pending: Vec<usize> = state
            .shared
            .iter()
            .enumerate()
            .filter(|(_, item)| item.status.state.is_pending())
            .map(|(i, _)| i)
            .collect();

        match selector {
            QueueSelector::First | QueueSelector::Last => {
                let index = if matches!(selector, QueueSelector::First) {
                    pending.first()
                } else {
                    pending.last()
                };
                match index {
                    Some(&i) if Self::dest_missing(&state.shared[i], nav_cwd) => {
                        SelectorResult::MissingDestination
                    }
                    Some(&i) => SelectorResult::Ready(vec![i]),
                    None => SelectorResult::NoItems,
                }
            }
            QueueSelector::Kind(kind) => {
                let canonical = Self::resolve_kind(kind);
                let matching: Vec<usize> = pending
                    .iter()
                    .copied()
                    .filter(|&i| state.shared[i].kind == canonical)
                    .collect();
                if matching.is_empty() {
                    SelectorResult::NoItems
                } else if matching
                    .iter()
                    .any(|&i| Self::dest_missing(&state.shared[i], nav_cwd))
                {
                    SelectorResult::MissingDestination
                } else {
                    SelectorResult::Ready(matching)
                }
            }
            QueueSelector::All => {
                let ready: Vec<usize> = pending
                    .iter()
                    .copied()
                    .filter(|&i| !Self::dest_missing(&state.shared[i], nav_cwd))
                    .collect();
                if ready.is_empty() {
                    SelectorResult::NoItems
                } else {
                    SelectorResult::Ready(ready)
                }
            }
            QueueSelector::Builtins => {
                let ready: Vec<usize> = pending
                    .iter()
                    .copied()
                    .filter(|&i| {
                        DEST_KINDS.contains(&state.shared[i].kind.as_str())
                            && !Self::dest_missing(&state.shared[i], nav_cwd)
                    })
                    .collect();
                if ready.is_empty() {
                    SelectorResult::NoItems
                } else {
                    SelectorResult::Ready(ready)
                }
            }
        }
    }

    /// Execute the shared items at `indices` against the effective
    /// navigation directory. Rows that are already started are skipped; no
    /// pending filtering happens here — callers select the rows. Each row
    /// runs in its own background task, described as `kind: {src}`.
    pub fn dispatch(
        indices: Vec<usize>,
        nav_cwd: Option<AbsPath>,
    ) {
        use crate::run::queue::execute::{is_identity_transfer, transfer_dest};

        // transfer destinations are resolved HERE, on the dispatcher thread
        // (config is main-thread TLS): unresolvable rows stay pending, and
        // identity transfers are reported as skipped — all before the
        // start count is computed
        let mut queue: Vec<QueueItem> = Vec::new();
        {
            let mut state = QUEUE_STATE.lock().unwrap();
            for i in indices {
                let Some(item) = state.shared.get_mut(i) else {
                    continue;
                };
                if item.status.state.is_started() {
                    continue;
                }
                if matches!(item.kind.as_str(), "copy" | "move" | "symlink") {
                    let Some(dest) = transfer_dest(item, nav_cwd.as_ref()) else {
                        continue; // no nav to resolve against: stays pending
                    };
                    // moves/symlinks onto themselves do nothing; copies
                    // still reach the worker so the conflict strategy can
                    // act (e.g. RenameSuffix duplicates). Such a row can
                    // never execute, so it becomes PendingErr — otherwise
                    // it would be re-selected and re-skipped forever.
                    if matches!(item.kind.as_str(), "move" | "symlink")
                        && is_identity_transfer(item, &dest)
                    {
                        item.status.state.store(QueueItemState::PendingErr);
                        TOAST::push_skipped();
                        continue;
                    }
                    item.data = dest.into_os_string();
                } else if item.kind == "extract" {
                    if item.data.is_empty() {
                        if nav_cwd.is_none() {
                            continue; // no nav to resolve against: stays pending
                        }
                    } else {
                        let base = nav_cwd
                            .as_deref()
                            .map(PathBuf::as_path)
                            .or_else(|| item.src.first().and_then(|s| s.parent()))
                            .unwrap_or_else(|| Path::new(""));
                        item.data = Path::new(&item.data).abs(base).into_os_string();
                    }
                }
                queue.push(item.clone());
            }
        }
        if queue.is_empty() {
            return;
        }

        TOAST::msg(format!("Starting {} items.", queue.len()), true);

        for item in queue {
            let nav = nav_cwd.clone();
            crate::run::queue::execute::perform(item, nav);
        }
    }

    // ------------- clear --------------

    /// Resolve a selector kind (which may omit an unambiguous prefix) to the
    /// canonical key stored in `QueueItem.kind`.
    fn resolve_kind<'a>(kind: &'a str) -> &'a str {
        if BUILTIN_KINDS.contains(&kind) {
            return kind;
        }
        menu_actions()
            .resolve(kind)
            .map(|(canonical, _)| canonical)
            .unwrap_or(kind)
    }

    /// Whether `kind` is covered by `selector`.
    fn kind_matches(
        selector: &QueueSelector,
        kind: &str,
    ) -> bool {
        match selector {
            QueueSelector::All => true,
            QueueSelector::Builtins => DEST_KINDS.contains(&kind),
            QueueSelector::First | QueueSelector::Last => true,
            QueueSelector::Kind(k) => Self::resolve_kind(k) == kind,
        }
    }

    /// Clear the pending rows matching `selector`; rows that failed before
    /// starting (`PendingErr`) clear alongside them, so dispatch-rejected
    /// rows never outlive a bulk clear. `First`/`Last` clear a single row.
    /// Returns whether any were removed.
    pub fn clear_selected(selector: &QueueSelector) -> bool {
        let mut state = QUEUE_STATE.lock().unwrap();
        let indices: Vec<usize> = state
            .shared
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                let state = item.status.state.load();
                (state == QueueItemState::Pending || state == QueueItemState::PendingErr)
                    && Self::kind_matches(selector, &item.kind)
            })
            .map(|(i, _)| i)
            .collect();
        let indices: Vec<usize> = match selector {
            QueueSelector::First => indices.first().copied().into_iter().collect(),
            QueueSelector::Last => indices.last().copied().into_iter().collect(),
            _ => indices,
        };
        if indices.is_empty() {
            return false;
        }
        for i in indices.into_iter().rev() {
            state.shared.remove(i);
        }
        true
    }

    /// Clear shared items that are complete.
    pub fn clear_completed_shared() {
        let mut state = QUEUE_STATE.lock().unwrap();
        state.shared.retain(|item| !item.status.state.is_complete());
    }

    // --------------- other ----------------
}

impl PartialEq for QueueItem {
    fn eq(
        &self,
        other: &Self,
    ) -> bool {
        self.src == other.src && self.kind == other.kind
    }
}

impl Eq for QueueItem {}

#[cfg(test)]
mod selector_tests {
    use super::*;

    #[test]
    fn selector_parsing() {
        assert_eq!(
            "".parse::<QueueSelector>().unwrap(),
            QueueSelector::Kind(String::new())
        );
        assert_eq!("all".parse::<QueueSelector>().unwrap(), QueueSelector::All);
        assert_eq!("ALL".parse::<QueueSelector>().unwrap(), QueueSelector::All);
        assert_eq!(
            "builtins".parse::<QueueSelector>().unwrap(),
            QueueSelector::Builtins
        );
        assert_eq!(
            "FIRST".parse::<QueueSelector>().unwrap(),
            QueueSelector::First
        );
        assert_eq!(
            "Last".parse::<QueueSelector>().unwrap(),
            QueueSelector::Last
        );
        // builtin kind names are ordinary kinds, not reserved selectors
        assert_eq!(
            "copy".parse::<QueueSelector>().unwrap(),
            QueueSelector::Kind("copy".into())
        );
        // custom keys preserve their case
        assert_eq!(
            "My-Action".parse::<QueueSelector>().unwrap(),
            QueueSelector::Kind("My-Action".into())
        );
    }

    #[test]
    fn selector_display() {
        assert_eq!(QueueSelector::All.to_string(), "All");
        assert_eq!(QueueSelector::Builtins.to_string(), "Builtins");
        assert_eq!(QueueSelector::First.to_string(), "First");
        assert_eq!(QueueSelector::Kind("k".into()).to_string(), "k");
    }

    #[test]
    fn selector_as_kind() {
        assert_eq!(QueueSelector::All.as_kind(), None);
        assert_eq!(QueueSelector::Builtins.as_kind(), None);
        assert_eq!(QueueSelector::First.as_kind(), None);
        assert_eq!(QueueSelector::Last.as_kind(), None);
        assert_eq!(QueueSelector::Kind("copy".into()).as_kind(), Some("copy"));
        assert_eq!(QueueSelector::Kind("zip".into()).as_kind(), Some("zip"));
    }

    #[test]
    fn test_is_valid_queue_kind() {
        assert!(!is_valid_queue_kind(""));
        assert!(!is_valid_queue_kind("all"));
        assert!(!is_valid_queue_kind("ALL"));
        assert!(!is_valid_queue_kind("builtins"));
        assert!(!is_valid_queue_kind("first"));
        assert!(!is_valid_queue_kind("last"));

        assert!(is_valid_queue_kind("copy"));
        assert!(is_valid_queue_kind("move"));
        assert!(is_valid_queue_kind("symlink"));
        assert!(is_valid_queue_kind("none"));
        assert!(is_valid_queue_kind("zip"));
        assert!(is_valid_queue_kind("my-action"));
    }

    #[test]
    fn test_validate_queue_kind() {
        // Builtins pass with or without custom actions map
        assert!(validate_queue_kind("copy", None).is_ok());
        assert!(validate_queue_kind("move", None).is_ok());
        assert!(validate_queue_kind("symlink", None).is_ok());
        assert!(validate_queue_kind("extract", None).is_ok());
        assert!(validate_queue_kind("none", None).is_ok());

        // Reserved selectors fail
        assert_eq!(
            validate_queue_kind("all", None).unwrap_err(),
            "Unknown queue kind: all"
        );
        assert_eq!(
            validate_queue_kind("ALL", None).unwrap_err(),
            "Unknown queue kind: ALL"
        );
        assert_eq!(
            validate_queue_kind("builtins", None).unwrap_err(),
            "Unknown queue kind: builtins"
        );
        assert_eq!(
            validate_queue_kind("first", None).unwrap_err(),
            "Unknown queue kind: first"
        );
        assert_eq!(
            validate_queue_kind("last", None).unwrap_err(),
            "Unknown queue kind: last"
        );
        assert_eq!(
            validate_queue_kind("", None).unwrap_err(),
            "Unknown queue kind: "
        );

        // Unknown custom action without map or global state
        assert_eq!(
            validate_queue_kind("unknown", None).unwrap_err(),
            "Unknown queue kind: unknown"
        );

        // Custom action with provided actions map
        let actions: crate::menu::MenuActions = toml::from_str(
            r#"
            [zip]
            command = "print('zip')"
            strategy = "Queue"
            "#,
        )
        .unwrap();

        assert!(validate_queue_kind("zip", Some(&actions)).is_ok());
        assert_eq!(
            validate_queue_kind("rar", Some(&actions)).unwrap_err(),
            "Unknown queue kind: rar"
        );
    }
}
