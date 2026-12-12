//! In-flight mount lifecycle.
//!
//! [`MountStatus::Pending`] is the one stored fact that cannot be derived from
//! a stat: a submit happened and its completion has not landed yet. This module
//! owns every transition of that fact — [`MountRegistry`] stays a pure store.
//!
//! [`begin`] inserts a Pending row unless the same mount is already in flight
//! (that idempotency is what absorbs the strategies' own "already mounting"
//! guards), [`complete_ok`] replaces the Pending row with the rows the mount
//! actually produced, and [`complete_err`] stamps it failed so the row stays as
//! a retry affordance.

use std::path::{Path, PathBuf};

use crate::run::{action::FsAction, state::GLOBAL};

use super::{
    MountError, MountRegistry, MountRow, MountStatus, MountStrategy, MountTable, discovery, health,
    lock,
    registry::{REGISTRY, push_replacing},
    source_key, sys,
};

/// The identity an in-flight mount is deduplicated by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlightKey {
    /// A disk image, by canonical source.
    Dmg(PathBuf),
    /// An archive extraction, by canonical source.
    Extract(PathBuf),
    /// An external volume, by device node.
    External(PathBuf),
}

impl FlightKey {
    /// The identity of a row that is about to begin, or `None` for strategies
    /// that do not use async flight rows (discovered remote mounts and foreground
    /// custom mounts).
    fn of(row: &MountRow) -> Option<Self> {
        match row.strategy {
            MountStrategy::Dmg => Some(Self::Dmg(source_key(&row.source))),
            MountStrategy::Extract => Some(Self::Extract(source_key(&row.source))),
            MountStrategy::External => Some(Self::External(source_key(&row.source))),
            MountStrategy::Remote | MountStrategy::Custom => None,
        }
    }

    /// Whether `row` is the row this key names.
    ///
    /// The comparison is raw, never canonicalized: resolving a source under
    /// the registry lock would let one source on a dead network mount wedge
    /// every registry read behind it. That is sound because every row a key
    /// names is registered with a canonical source — each strategy and
    /// discovery's image adoption resolve through [`source_key`] — while a
    /// discovered external volume is always settled and is therefore only
    /// ever matched by the registry's destination-based replacement.
    fn identifies(
        &self,
        row: &MountRow,
    ) -> bool {
        match self {
            Self::Dmg(source) => row.strategy == MountStrategy::Dmg && &row.source == source,
            Self::Extract(source) => {
                row.strategy == MountStrategy::Extract && &row.source == source
            }
            Self::External(device) => {
                row.strategy == MountStrategy::External && &row.source == device
            }
        }
    }
}

/// Whether a completion should open the mounts view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompleteNotify {
    /// Refresh an open mounts view; never open one.
    ReloadOnly,
    /// Open the mounts view unless it is already current: an image's volumes
    /// are the only way to choose among them.
    AutoOpen,
}

impl CompleteNotify {
    fn send(self) {
        match self {
            Self::AutoOpen if !discovery::is_view_active() => {
                GLOBAL::send_action(FsAction::ShowMounts);
            }
            _ => GLOBAL::send_action(FsAction::ReloadMounts),
        }
    }
}

/// Start the flight for `row`: register it as Pending and wake an open mounts
/// view. `None` when the same mount is already in flight, in which case the
/// caller must not start a second one.
pub fn begin(mut row: MountRow) -> Option<u64> {
    row.status = MountStatus::Pending;
    let key = FlightKey::of(&row);
    let dest = row.dest.clone();
    let id = MountRegistry::register_unless(row, |existing| {
        existing.status == MountStatus::Pending
            && (key.as_ref().is_some_and(|key| key.identifies(existing))
                || (dest.is_some() && existing.dest == dest))
    })?;
    discovery::reload_if_active();
    Some(id)
}

/// The flight landed: replace the Pending row with `rows`.
///
/// A `Dmg` completion also drops the source's failed and dead rows: a retry
/// cannot reuse an old mount point, so keeping them would pile up inactive rows
/// per attempt. A `Custom` completion replaces the named row in place (its id
/// survives) and takes over `ours`/`cleanup`.
pub fn complete_ok(
    key: FlightKey,
    mut rows: Vec<MountRow>,
    notify: CompleteNotify,
) {
    sys::invalidate_mount_table();

    // Load the fresh table before taking REGISTRY (keeps CACHE -> REGISTRY
    // ordering consistent everywhere) for superseded-Dmg pruning and fs_type
    // enrichment.
    let needs_table = matches!(key, FlightKey::Dmg(_))
        || rows.iter().any(|row| {
            row.strategy != MountStrategy::Extract && row.dest.is_some() && row.fs_type.is_empty()
        });
    let table = needs_table.then(sys::cached_mount_table);
    if let Some(table) = table.as_ref() {
        for row in &mut rows {
            if row.strategy != MountStrategy::Extract
                && row.fs_type.is_empty()
                && let Some(dest) = row.dest.as_deref()
                && let Some(fs_type) = table.fstype_of(dest)
            {
                row.fs_type = fs_type.to_string();
            }
        }
    }

    let mut dests = Vec::with_capacity(rows.len());
    super::arm_exit_hook();
    {
        let mut registry = lock(&REGISTRY);
        match &key {
            FlightKey::Dmg(_) => {
                let table = table.as_ref().expect("loaded above");
                registry.retain(|row| !is_superseded_dmg_row(row, &key, table));
            }
            FlightKey::Extract(_) | FlightKey::External(_) => {
                registry.retain(|row| !(row.status == MountStatus::Pending && key.identifies(row)));
            }
        }

        for row in rows {
            if let Some(dest) = &row.dest {
                dests.push(dest.clone());
            }
            push_replacing(&mut registry, row);
        }
    }

    for dest in dests {
        health::clear(&dest);
    }
    notify.send();
}

/// The flight failed: the pending row becomes a failed row, `dest` naming
/// whatever was reserved for it (an extraction's workdir, whose partial tree
/// stays enterable) and `error` recording the failure diagnostic.
pub fn complete_err(
    key: FlightKey,
    err_dest: Option<PathBuf>,
    error: MountError,
) {
    {
        let mut registry = lock(&REGISTRY);
        for row in registry.iter_mut() {
            if row.status == MountStatus::Pending && key.identifies(row) {
                row.status = MountStatus::Failed;
                row.dest = err_dest.clone();
                row.last_error = Some(error.clone());
            }
        }
    }
    sys::invalidate_mount_table();
    discovery::reload_if_active();
}

/// Whether `row` is a row of the same image the completion supersedes: its
/// pending placeholder, a failed attempt, or a volume that is gone.
fn is_superseded_dmg_row(
    row: &MountRow,
    key: &FlightKey,
    table: &MountTable,
) -> bool {
    row.strategy == MountStrategy::Dmg
        && key.identifies(row)
        && (row.status == MountStatus::Pending
            || row.status == MountStatus::Failed
            || !row.is_live_with(table))
}

/// Begin an archive extraction; `dest` is its reserved workdir.
pub fn begin_extract(
    source: &Path,
    dest: &Path,
) -> Option<u64> {
    begin(MountRow::pending_extract(
        source_key(source),
        dest.to_path_buf(),
    ))
}

/// Complete an archive extraction (`Success`, or `Failed` with its partial
/// tree and diagnostic). Never opens the mounts view: a preview extraction
/// fills in place.
pub fn complete_extract(
    source: &Path,
    dest: PathBuf,
    status: MountStatus,
    error: Option<MountError>,
) {
    let source = source_key(source);
    complete_ok(
        FlightKey::Extract(source.clone()),
        vec![MountRow::extraction(source, dest, status).with_error(error)],
        CompleteNotify::ReloadOnly,
    );
}

/// Begin attaching an image.
pub fn begin_dmg(source: &Path) -> Option<u64> {
    begin(MountRow::pending_dmg(source_key(source)))
}

/// Complete an image attach with the volumes the backend mounted; `ours` says
/// whether this process attached them.
pub fn complete_dmg_ok(
    source: &Path,
    points: &[PathBuf],
    ours: bool,
) {
    let source = source_key(source);
    let rows = points
        .iter()
        .map(|point| {
            if ours {
                MountRow::attached(source.clone(), point.clone())
            } else {
                MountRow::adopted(source.clone(), point.clone())
            }
        })
        .collect();
    complete_ok(FlightKey::Dmg(source), rows, CompleteNotify::AutoOpen);
}

/// Fail an image attach: the source's row stays as the retry affordance.
pub fn complete_dmg_err(
    source: &Path,
    error: MountError,
) {
    complete_err(FlightKey::Dmg(source_key(source)), None, error);
}

/// Begin mounting an external device, keeping `name` as the row's display
/// label.
pub fn begin_external(
    device: &Path,
    name: &str,
) -> Option<u64> {
    begin(MountRow::pending_external(
        source_key(device),
        name.to_string(),
    ))
}

/// Complete an external-volume mount with the mount points the backend found.
pub fn complete_external_ok(
    device: &Path,
    points: &[PathBuf],
) {
    let device = source_key(device);
    let rows = points
        .iter()
        .map(|point| MountRow::external(device.clone(), point.clone()))
        .collect();
    complete_ok(
        FlightKey::External(device),
        rows,
        CompleteNotify::ReloadOnly,
    );
}

/// Fail an external-volume mount.
pub fn complete_external_err(
    device: &Path,
    error: MountError,
) {
    complete_err(FlightKey::External(source_key(device)), None, error);
}
