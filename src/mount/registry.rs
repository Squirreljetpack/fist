//! The mount registry: every mount row known to this process, the reads the
//! views and the mount strategies make of it, and the identity-based
//! replacement that keeps a retried mount on its own row.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use super::{
    MountError, MountRow, MountState, MountStatus, MountStrategy, arm_exit_hook, lock, source_key,
    sys,
};

/// Every known mount row, oldest first. The view reads it, mount completions
/// write it, and nothing prunes it.
pub(super) static REGISTRY: Mutex<Vec<MountRow>> = Mutex::new(Vec::new());

/// Namespace for the mount registry.
pub struct MountRegistry;

impl MountRegistry {
    /// Record a settled mount, replacing the row that stands for the same
    /// mount (by name, device, or destination) so a retried mount updates its
    /// row instead of piling up a duplicate. The replaced row keeps its id.
    pub fn register(row: MountRow) -> u64 {
        arm_exit_hook();
        push_replacing(&mut lock(&REGISTRY), row)
    }

    /// Record `row` unless `duplicate` reports a registered row it must not
    /// stand beside. The check and the insert happen under one lock, so two
    /// callers cannot both decide to go ahead.
    pub fn register_unless(
        row: MountRow,
        duplicate: impl Fn(&MountRow) -> bool,
    ) -> Option<u64> {
        arm_exit_hook();
        let mut registry = lock(&REGISTRY);
        if registry.iter().any(duplicate) {
            return None;
        }
        Some(push_replacing(&mut registry, row))
    }

    /// Every row, newest first, unpruned.
    pub fn rows() -> Vec<MountRow> {
        lock(&REGISTRY).iter().rev().cloned().collect()
    }

    /// Every row with its derived display state, newest first, against one
    /// mount-table snapshot.
    pub fn rows_with_state() -> Vec<(MountRow, MountState)> {
        let table = sys::cached_mount_table();
        // rows clone out first: state derivation can stat (an extraction's
        // liveness), and a stat on a dead remote mount must not hold the
        // registry
        let rows: Vec<MountRow> = lock(&REGISTRY).iter().rev().cloned().collect();
        rows.into_iter()
            .map(|row| {
                let state = row.state_with(&table);
                (row, state)
            })
            .collect()
    }

    /// The row with `id`, if it is still registered.
    pub fn get(id: u64) -> Option<MountRow> {
        lock(&REGISTRY).iter().find(|row| row.id == id).cloned()
    }

    /// The rows `source` materialized, oldest first: none when it has not been
    /// mounted before, one for the usual single destination, several for a
    /// multi-volume image or repeated attempts. Reading moves the source's
    /// rows to the newest position of the picker's order.
    pub fn rows_for(source: &Path) -> Vec<(MountRow, MountState)> {
        let source = source_key(source);
        let table = sys::cached_mount_table();
        // the reordering runs under the lock; state derivation stats outside
        // it (see [`Self::rows_with_state`])
        let used: Vec<MountRow> = {
            let mut registry = lock(&REGISTRY);
            let (used, rest): (Vec<MountRow>, Vec<MountRow>) =
                registry.drain(..).partition(|row| row.source == source);
            registry.extend(used.iter().cloned());
            registry.extend(rest);
            used
        };

        used.into_iter()
            .map(|row| {
                let state = row.state_with(&table);
                (row, state)
            })
            .collect()
    }

    /// Whether any row is registered, dead rows included: the mounts view
    /// stays reachable for retry and cleanup while session history exists.
    pub fn is_empty() -> bool {
        lock(&REGISTRY).is_empty()
    }

    /// The row for `dest` that still stands for a mount there: settled and
    /// live, or in flight.
    pub fn find_dest(dest: &Path) -> Option<MountRow> {
        let table = sys::cached_mount_table();
        let candidates: Vec<MountRow> = lock(&REGISTRY)
            .iter()
            .rev()
            .filter(|row| row.dest.as_deref() == Some(dest))
            .cloned()
            .collect();
        candidates
            .into_iter()
            .find(|row| row.status == MountStatus::Pending || row.is_live_with(&table))
    }

    /// The source that materialized `dest`: a settled registry row, or the
    /// extraction currently writing there.
    pub fn source_of(dest: &Path) -> Option<PathBuf> {
        Self::find_dest(dest)
            .filter(|row| !row.source.as_os_str().is_empty())
            .map(|row| row.source)
            .or_else(|| crate::unzip::running_source(dest))
    }

    /// Store a custom mount's resolved target, status, and filesystem type,
    /// keeping its identity and ownership flags.
    pub fn update_custom(
        name: &str,
        dest: Option<PathBuf>,
        status: MountStatus,
        fs_type: Option<&str>,
    ) -> bool {
        let mut registry = lock(&REGISTRY);
        for row in registry.iter_mut() {
            if row.strategy == MountStrategy::Custom && row.name == name {
                let was_live = row.status == MountStatus::Success && row.dest.is_some();
                row.dest = dest;
                row.status = status;
                if let Some(fs_type) = fs_type {
                    row.fs_type = fs_type.to_string();
                }
                if status == MountStatus::Success && (row.dest.is_none() || !was_live) {
                    row.last_error = None;
                }
                return true;
            }
        }
        false
    }

    /// Clear `last_error` on non-custom rows that transitioned from live to
    /// inactive (`status == Success` and no longer live in `table`).
    pub fn clear_stale_errors(table: &sys::MountTable) {
        let mut registry = lock(&REGISTRY);
        for row in registry.iter_mut() {
            if row.strategy != MountStrategy::Custom
                && row.status == MountStatus::Success
                && row.last_error.is_some()
                && !row.is_live_with(table)
            {
                row.last_error = None;
            }
        }
    }

    /// Update a custom mount after a foreground `mount` attempt succeeded.
    pub fn finish_custom_mount(
        name: &str,
        dest: Option<PathBuf>,
        status: MountStatus,
        fs_type: Option<&str>,
        cleanup: bool,
    ) {
        let mut registry = lock(&REGISTRY);
        if let Some(row) = registry
            .iter_mut()
            .find(|row| row.strategy == MountStrategy::Custom && row.name == name)
        {
            row.dest = dest;
            row.status = status;
            row.fs_type = fs_type.unwrap_or_default().to_string();
            row.ours = true;
            row.cleanup = cleanup;
            row.last_error = None;
        }
    }

    /// Record a failed custom mount attempt on row `id`.
    pub fn fail_custom(
        id: u64,
        error: MountError,
    ) {
        let mut registry = lock(&REGISTRY);
        if let Some(row) = registry.iter_mut().find(|row| row.id == id) {
            row.status = MountStatus::Failed;
            row.last_error = Some(error);
        }
    }

    /// The custom row claiming `mount_point`, if any.
    pub fn find_custom_at(mount_point: &Path) -> Option<MountRow> {
        lock(&REGISTRY)
            .iter()
            .rev()
            .find(|row| {
                row.strategy == MountStrategy::Custom && row.dest.as_deref() == Some(mount_point)
            })
            .cloned()
    }

    /// Record or clear the last error diagnostic on row `id`.
    pub fn set_error(
        id: u64,
        error: Option<MountError>,
    ) {
        let mut registry = lock(&REGISTRY);
        if let Some(row) = registry.iter_mut().find(|row| row.id == id) {
            row.last_error = error;
        }
    }

    /// Clear any failure state on row `id` after an explicit unmount or cleanup
    /// succeeds, so it settles cleanly as `Inactive`.
    pub fn clear_failure(id: u64) {
        let mut registry = lock(&REGISTRY);
        if let Some(row) = registry.iter_mut().find(|row| row.id == id) {
            row.last_error = None;
            if row.status == MountStatus::Failed {
                row.status = MountStatus::Success;
            }
        }
    }

    /// Remove row `id` from the registry (used when dismissing a dead row).
    pub fn remove(id: u64) -> bool {
        let mut registry = lock(&REGISTRY);
        let before = registry.len();
        registry.retain(|row| row.id != id);
        registry.len() != before
    }

    /// Drop any discovered `Remote` row whose destination is now owned by a
    /// configured `Custom` mount so both do not appear side by side.
    pub fn remove_remote_at(dests: &[PathBuf]) {
        if dests.is_empty() {
            return;
        }
        let mut registry = lock(&REGISTRY);
        registry.retain(|row| {
            !(row.strategy == MountStrategy::Remote
                && row.status != MountStatus::Pending
                && row
                    .dest
                    .as_ref()
                    .is_some_and(|dest| dests.iter().any(|owned| owned == dest)))
        });
    }

    /// The row of the custom mount `name`, if it is registered.
    pub fn custom_row(name: &str) -> Option<MountRow> {
        lock(&REGISTRY)
            .iter()
            .find(|row| row.strategy == MountStrategy::Custom && row.name == name)
            .cloned()
    }
}

/// Insert `row` into `registry`, taking over the id of the row it replaces.
pub(super) fn push_replacing(
    registry: &mut Vec<MountRow>,
    mut row: MountRow,
) -> u64 {
    if let Some(index) = registry
        .iter()
        .position(|existing| replaces(existing, &row))
    {
        let prev = registry.remove(index);
        row.id = prev.id;
        if row.fs_type.is_empty() && row.status == MountStatus::Pending {
            row.fs_type = prev.fs_type;
        }
    }
    let id = row.id;
    registry.push(row);
    id
}

/// Whether `row` is the row `candidate` stands for.
fn replaces(
    row: &MountRow,
    candidate: &MountRow,
) -> bool {
    if row.strategy != candidate.strategy {
        return false;
    }
    match candidate.strategy {
        MountStrategy::Custom => row.name == candidate.name,
        MountStrategy::External => {
            row.source == candidate.source
                || (candidate.dest.is_some() && row.dest == candidate.dest)
        }
        MountStrategy::Dmg | MountStrategy::Extract | MountStrategy::Remote => {
            candidate.dest.is_some() && row.dest == candidate.dest
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path no other test (and no real mount) uses; `source_key` leaves it
    /// alone because it cannot be canonicalized.
    fn source(name: &str) -> PathBuf {
        PathBuf::from(format!("/__fist_mount_test__/{name}"))
    }

    #[test]
    fn dead_rows_survive_reads_and_are_not_resolved() {
        let src = source("dead/disk.img");
        let dest = source("dead/mnt");
        MountRegistry::register(MountRow::attached(src.clone(), dest.clone()));
        let id = MountRegistry::rows_for(&src)[0].0.id;

        assert!(
            MountRegistry::rows()
                .iter()
                .any(|row| row.source == src && row.dest.as_deref() == Some(dest.as_path()))
        );
        assert!(MountRegistry::get(id).is_some());
        // a dead destination must not resolve to a row
        assert!(MountRegistry::find_dest(&dest).is_none());
        assert!(!MountRegistry::is_empty());
    }

    #[test]
    fn custom_rows_replace_by_name_and_keep_their_id() {
        let name = "__fist_mount_test_custom__";
        MountRegistry::register(MountRow::custom(name));
        let id = MountRegistry::custom_row(name)
            .expect("registered by name")
            .id;
        assert_eq!(MountRegistry::custom_row(name).unwrap().dest, None);

        let dest = source("custom/mnt");
        MountRegistry::register(MountRow {
            dest: Some(dest.clone()),
            status: MountStatus::Failed,
            ours: true,
            cleanup: true,
            ..MountRow::custom(name)
        });

        let rows: Vec<MountRow> = MountRegistry::rows()
            .into_iter()
            .filter(|row| row.name == name)
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].dest, Some(dest));
        assert_eq!(rows[0].status, MountStatus::Failed);
        assert!(rows[0].ours && rows[0].cleanup);
    }

    #[test]
    fn remote_rows_are_deduplicated_by_destination() {
        let dest = source("remote/mnt");
        MountRegistry::register(MountRow::remote(PathBuf::from("srv:/one"), dest.clone()));
        MountRegistry::register(MountRow::remote(PathBuf::from("srv:/two"), dest.clone()));

        let rows: Vec<MountRow> = MountRegistry::rows()
            .into_iter()
            .filter(|row| row.dest.as_deref() == Some(dest.as_path()))
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, PathBuf::from("srv:/two"));
    }

    #[test]
    fn update_custom_preserves_unmount_error_while_mount_stays_live() {
        let name = "__fist_mount_test_custom_unmount_err__";
        let dest = source("custom/live");
        MountRegistry::register(MountRow::custom(name));
        let id = MountRegistry::custom_row(name).unwrap().id;

        // Failed mount error is cleared when the mount transitions to live.
        MountRegistry::fail_custom(id, MountError::msg("mount failed"));
        assert!(MountRegistry::update_custom(
            name,
            Some(dest.clone()),
            MountStatus::Success,
            Some("nfs"),
        ));
        assert_eq!(MountRegistry::get(id).unwrap().last_error, None);

        // Failed unmount error on an already-live mount survives probe ticks.
        MountRegistry::set_error(id, Some(MountError::msg("resource busy")));
        assert!(MountRegistry::update_custom(
            name,
            Some(dest.clone()),
            MountStatus::Success,
            Some("nfs"),
        ));
        assert_eq!(
            MountRegistry::get(id).unwrap().last_error,
            Some(MountError::msg("resource busy"))
        );

        // Transitioning Mounted -> Inactive clears the stale unmount error.
        assert!(MountRegistry::update_custom(
            name,
            None,
            MountStatus::Success,
            None,
        ));
        assert_eq!(MountRegistry::get(id).unwrap().last_error, None);
    }

    #[test]
    fn clear_stale_errors_clears_inactive_remote_but_keeps_failed() {
        let live_dest = source("remote/live");
        let gone_dest = source("remote/gone");
        let failed_src = source("dmg/failed.img");

        let live_id = MountRegistry::register(MountRow::remote(
            PathBuf::from("srv:/live"),
            live_dest.clone(),
        ));
        MountRegistry::set_error(live_id, Some(MountError::msg("busy")));

        let gone_id = MountRegistry::register(MountRow::remote(
            PathBuf::from("srv:/gone"),
            gone_dest.clone(),
        ));
        MountRegistry::set_error(gone_id, Some(MountError::msg("busy")));

        let failed_id = MountRegistry::register(
            MountRow {
                status: MountStatus::Failed,
                ..MountRow::pending_dmg(failed_src.clone())
            }
            .with_error(Some(MountError::msg("attach failed"))),
        );

        let table = sys::MountTable::from_entries(vec![sys::SystemMount {
            mount_point: live_dest,
            source: PathBuf::from("srv:/live"),
            fstype: "nfs".to_string(),
            is_local: false,
        }]);
        MountRegistry::clear_stale_errors(&table);

        assert_eq!(
            MountRegistry::get(live_id).unwrap().last_error,
            Some(MountError::msg("busy"))
        );
        assert_eq!(MountRegistry::get(gone_id).unwrap().last_error, None);
        assert_eq!(
            MountRegistry::get(failed_id).unwrap().last_error,
            Some(MountError::msg("attach failed"))
        );
    }
}
