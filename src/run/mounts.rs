//! The mounts view: entering, reloading and unmounting through it, and the
//! mounts the main view drives when a file is advanced into.

use std::path::PathBuf;

use matchmaker::{
    acs,
    action::Actions,
    message::Interrupt,
    nucleo::{Color, Span},
};
use ratatui::text::Line;

use crate::{
    abspath::AbsPath,
    aliases::MMState,
    mount::{self, UnmountOutcome},
    run::{
        action::FsAction,
        item::short_display,
        populate::reset_mounts_empty_toast,
        register::ExecutionMode,
        reload::{enter_dir_view, fs_reload},
        state::{GLOBAL, STACK, STORE, TASKS, TOAST, ToastStyle},
        view::FsView,
    },
    ui::confirm_overlay::ConfirmPrompt,
    unzip,
};

const UNRESPONSIVE_TOAST: &str = "Mount unresponsive — Delete to force-unmount";

/// Queued foreground custom-mount operation executed inside `Interrupt::Execute`
/// while the TUI alternate screen and raw mode are suspended.
#[derive(Debug)]
enum PendingCustomOp {
    Mount { id: u64, name: String },
    Unmount(Vec<(u64, bool)>),
}

/// Dispatch `op` synchronously on the foreground terminal when `Interrupt::Execute` fires.
fn dispatch_custom_fg(
    state: &mut MMState<'_>,
    op: PendingCustomOp,
) {
    STORE::set(op);
    state.discriminant_payload = Some(ExecutionMode::CustomMount.discriminant());
    state.set_interrupt(Interrupt::Execute, String::new());
}

/// Execute the queued foreground custom-mount operation after `matchmaker`
/// has suspended the TUI.
pub(crate) fn run_custom_fg() {
    let Some(op) = STORE::take::<PendingCustomOp>() else {
        return;
    };
    match op {
        PendingCustomOp::Mount { id, name } => {
            if let Err(err) = mount::custom::mount_fg(id, &name) {
                TOAST::push(
                    ToastStyle::Error,
                    "Failed to mount",
                    [Span::raw(format!("{name}: {}", error_summary(&err)))],
                );
            }
        }
        PendingCustomOp::Unmount(rows) => {
            unmount_rows_with_feedback(rows);
        }
    }
}

/// Retry `row`'s mount: strategies with [`mount::MountStrategy::yields_tui`]
/// (`Custom`) run synchronously in the foreground terminal; all other
/// strategies run asynchronously on the blocking pool.
fn retry_mount_row(
    state: &mut MMState<'_>,
    row: mount::MountRow,
) {
    let label = row_prompt_label(&row);
    if row.strategy.yields_tui() {
        if let Err(err) = mount::custom::validate_mount(&row.name) {
            TOAST::push(
                ToastStyle::Error,
                "Failed to mount",
                [Span::raw(format!("{label}: {}", error_summary(&err)))],
            );
            return;
        }
        dispatch_custom_fg(
            state,
            PendingCustomOp::Mount {
                id: row.id,
                name: row.name,
            },
        );
    } else if let Err(err) = mount::remount_row(row.id) {
        TOAST::push(
            ToastStyle::Error,
            "Failed to mount",
            [Span::raw(format!("{label}: {}", error_summary(&err)))],
        );
    }
}

/// Whether the mounts view is current.
pub(crate) fn in_mounts_view() -> bool {
    STACK::with_current(|p| matches!(p, FsView::Mounts { .. }))
}

/// The actions the mounts view opts in to. Anything else is dropped there:
/// file mutations have no meaning on a mount row, and their handlers would
/// act on the row's destination directory (or on an empty path) instead.
pub(crate) fn is_mounts_view_action(fa: &FsAction) -> bool {
    matches!(
        fa,
        // the view's own operations
        FsAction::Confirm
            | FsAction::Advance
            | FsAction::Back
            | FsAction::Remount
            | FsAction::ReloadMounts
            | FsAction::Unmount(_)
            | FsAction::Delete(_)
            | FsAction::Trash(_)
            | FsAction::Mounts
            | FsAction::Help
            | FsAction::CopyPath
            | FsAction::LockPrompt(_)
            | FsAction::JumpOrAccept(_)
        // safe view and UI switches
            | FsAction::Undo
            | FsAction::Redo
            | FsAction::ShowQueue
            | FsAction::ShowViews
            | FsAction::History
            | FsAction::OpenStash(_)
            | FsAction::Programs
            | FsAction::Lessfilter { .. }
            | FsAction::ShowPreview
    )
}

/// Bindmap whitelist applied while the mounts view is active: delegates custom
/// actions to [`is_mounts_view_action`] and drops shell/command execution
/// builtins (while keeping empty `Reload`/`Print` which the view handles).
pub(crate) fn mounts_view_action_filter(
    a: &matchmaker::action::Action<FsAction>
) -> Option<Actions<FsAction>> {
    use matchmaker::action::Action;
    let keep = match a {
        Action::Custom(fa) => is_mounts_view_action(fa),
        Action::Execute(_)
        | Action::ExecuteAsync(_)
        | Action::ExecuteThen(_)
        | Action::ExecuteSilent(_)
        | Action::Become(_)
        | Action::BecomeSilent(_)
        | Action::Store(_) => false,
        Action::Reload(s) | Action::Print(s) => s.is_empty(),
        _ => true,
    };
    if keep { None } else { Some(acs![]) }
}

/// The accept behavior of the mounts view, when it is current: `None` accepts a
/// settled row through the normal path, which leaves `fs` for its destination.
/// A row whose mount is not up is retried in place, and a row with nothing to
/// open is a no-op. Emitted actions are not re-aliased, so the row's state is
/// resolved here rather than through a second `Accept`.
pub(crate) fn mounts_accept(state: &MMState<'_>) -> Option<Actions<FsAction>> {
    if !in_mounts_view() {
        return None;
    }
    match state.current_raw().and_then(|item| item.mount_state()) {
        Some(mount::MountState::Mounted) => None,
        Some(mount::MountState::Failed | mount::MountState::Inactive) => {
            Some(acs![FsAction::Remount])
        }
        Some(mount::MountState::Unresponsive) => {
            TOAST::notice(ToastStyle::Warning, UNRESPONSIVE_TOAST);
            Some(acs![])
        }
        Some(mount::MountState::Pending) | None => Some(acs![]),
    }
}

/// Reload the mounts view without moving the cursor: the ~2s discovery refresh
/// must not move the cursor under the user, so the index is restored once the
/// listing has landed.
pub(crate) fn reload_mounts_view(state: &mut MMState<'_>) {
    let idx = (!state.picker_ui.results.cursor_disabled()).then(|| state.picker_ui.results.index());
    fs_reload(state, false, false);
    if let Some(idx) = idx {
        STORE::set(idx);
    }
}

/// Toggle the mounts view: entering it from elsewhere saves the input;
/// pressing it again leaves.
pub(crate) fn toggle_mounts_view(state: &mut MMState<'_>) {
    if in_mounts_view() {
        if STACK::stack_prev() {
            fs_reload(state, true, true);
        }
    } else {
        let (content, index) = state.get_content_and_index();
        STACK::save_input(content, index);
        reset_mounts_empty_toast();
        mount::discovery::reset_visit_scanned();
        STACK::set_or_push(FsView::new_mounts());
        fs_reload(state, true, false);
    }
}

/// Leave the mounts view to the previous stack entry (`Back`).
pub(crate) fn pop_mounts_view(state: &mut MMState<'_>) {
    if STACK::stack_prev() {
        fs_reload(state, true, true);
    }
}

/// Retry the highlighted row's mount: the view's discovery refresh shows the
/// outcome, and the view is never left.
pub(crate) fn remount_selected(state: &mut MMState<'_>) {
    let Some(row) = state
        .current_raw()
        .and_then(|item| item.value())
        .and_then(mount::MountRegistry::get)
    else {
        return;
    };
    match row.state() {
        // nothing to retry: an attach that ran again would map an
        // image that is already mapped
        mount::MountState::Mounted => TOAST::notice(ToastStyle::Normal, "Already mounted"),
        mount::MountState::Pending => {}
        mount::MountState::Unresponsive => TOAST::notice(ToastStyle::Warning, UNRESPONSIVE_TOAST),
        _ => retry_mount_row(state, row),
    }
}

/// `Advance` on a mounts row: enter a settled destination, retry a mount that
/// is not up, and stay in the view otherwise.
pub(crate) fn advance_mount_row(
    state: &mut MMState<'_>,
    id: u64,
) {
    let Some(row) = mount::MountRegistry::get(id) else {
        return;
    };
    match row.state() {
        mount::MountState::Mounted => {
            if let Some(dest) = row.dest {
                enter_dir_view(state, AbsPath::new_unchecked(dest));
            }
        }
        mount::MountState::Failed => {
            // a failed extraction still has its partial contents; any other
            // strategy is retried in place
            if row.strategy == mount::MountStrategy::Extract
                && let Some(dest) = row.dest.clone()
                && dest.is_dir()
            {
                enter_dir_view(state, AbsPath::new_unchecked(dest));
                TOAST::push(
                    ToastStyle::Warning,
                    "Entering",
                    [Span::raw("failed extraction")],
                );
            } else {
                retry_mount_row(state, row);
            }
        }
        mount::MountState::Inactive => retry_mount_row(state, row),
        mount::MountState::Pending => TOAST::notice(ToastStyle::Info, "Mount in progress"),
        mount::MountState::Unresponsive => TOAST::notice(ToastStyle::Warning, UNRESPONSIVE_TOAST),
    }
}

/// Mount `path` through `strategy`, entering the destination it yields. A
/// strategy that is prepared in the background or produced several
/// destinations reports that itself, and the view shows the outcome.
fn mount_and_enter(
    state: &mut MMState<'_>,
    strategy: mount::MountStrategy,
    path: &AbsPath,
) {
    match strategy.mount(path) {
        Ok(Some(dest)) => {
            enter_dir_view(state, dest.clone());
            // a preview extraction fills in entry by entry: keep the watcher
            // on it through the event storm
            if strategy == mount::MountStrategy::Extract {
                unzip::must_watch(dest.as_path());
            }
        }
        Ok(None) => {}
        Err(err) => TOAST::notice(
            ToastStyle::Error,
            format!(
                "Failed to mount {}: {err}",
                short_display(path, None).content
            ),
        ),
    }
}

/// `Advance` on a file in the main views: enter what it already mounted, watch
/// what is being extracted, retry what failed, and otherwise mount it through
/// the strategy detected for it. Returns `false` when the file has no mount
/// handling, leaving the caller to its edit fallback.
pub(crate) fn advance_file_mount(
    state: &mut MMState<'_>,
    path: &AbsPath,
    record_source: impl FnOnce(),
) -> bool {
    let rows = mount::MountRegistry::rows_for(path.as_path());

    // a settled destination is entered: the single one directly, a
    // multi-volume image through the view that lists them
    let mounted: Vec<PathBuf> = rows
        .iter()
        .filter(|(_, state)| *state == mount::MountState::Mounted)
        .filter_map(|(row, _)| row.dest.clone())
        .collect();
    if !mounted.is_empty() {
        record_source();
        match mounted.as_slice() {
            [dest] => enter_dir_view(state, AbsPath::new_unchecked(dest.clone())),
            _ => GLOBAL::send_action(FsAction::Mounts),
        }
        return true;
    }

    // in flight: an extraction reserves its workdir up front, so it can be
    // watched filling in; an attach has no destination until the backend lands
    if let Some((row, _)) = rows
        .iter()
        .find(|(_, state)| *state == mount::MountState::Pending)
    {
        if row.strategy == mount::MountStrategy::Extract
            && let Some(dest) = row.dest.clone()
            && dest.is_dir()
        {
            record_source();
            enter_dir_view(state, AbsPath::new_unchecked(dest.clone()));
            unzip::must_watch(dest.as_path());
        } else {
            TOAST::notice(
                ToastStyle::Info,
                format!("Already mounting {}", short_display(path, None).content),
            );
        }
        return true;
    }

    // a failed extraction may still hold usable contents
    if let Some((row, _)) = rows.iter().find(|(row, state)| {
        *state == mount::MountState::Failed
            && row.strategy == mount::MountStrategy::Extract
            && row.dest.as_deref().is_some_and(unzip::is_live)
    }) {
        if let Some(dest) = row.dest.clone() {
            record_source();
            enter_dir_view(state, AbsPath::new_unchecked(dest));
            // after the switch: entering a view clears the toasts of the one
            // left
            TOAST::push(
                ToastStyle::Warning,
                "Entering",
                [Span::raw("failed extraction")],
            );
        }
        return true;
    }

    // every row is inactive: mount the file again through the strategy of the
    // first attempt
    if let Some((row, _)) = rows.first() {
        let strategy = row.strategy;
        record_source();
        TOAST::notice(
            ToastStyle::Info,
            format!("Remounting: {}", short_display(path, None).content),
        );
        mount_and_enter(state, strategy, path);
        return true;
    }

    // nothing is known about the file: images and archives are mounted into
    // navigable directories
    if let Some(strategy) = mount::MountStrategy::detect(path.as_path()) {
        record_source();
        mount_and_enter(state, strategy, path);
        return true;
    }

    false
}

/// Human-readable label for a mount row in confirmation prompts.
fn row_prompt_label(row: &mount::MountRow) -> String {
    if !row.name.is_empty() {
        return row.name.clone();
    }
    let path = row.dest.as_deref().unwrap_or(row.source.as_path());
    short_display(path, None).content.into_owned()
}

fn error_summary(err: &mount::MountError) -> String {
    let text = err.to_string();
    text.lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_string())
        .unwrap_or(text)
}

fn unmount_rows_with_feedback(rows: impl IntoIterator<Item = (u64, bool)>) {
    for (row_id, force) in rows {
        let label = mount::MountRegistry::get(row_id)
            .map(|row| row_prompt_label(&row))
            .unwrap_or_default();
        match mount::unmount_row(row_id, force) {
            Ok(UnmountOutcome::Unmounted) => {
                TOAST::push(ToastStyle::Success, "Unmounted", [Span::raw(label)]);
            }
            Ok(UnmountOutcome::Removed) => {
                TOAST::push(ToastStyle::Success, "Removed", [Span::raw(label)]);
            }
            Ok(UnmountOutcome::Nothing) => {
                TOAST::notice(ToastStyle::Normal, "Nothing to unmount");
            }
            Err(err) => {
                TOAST::push(
                    ToastStyle::Error,
                    "Failed to unmount",
                    [Span::raw(format!("{label}: {}", error_summary(&err)))],
                );
            }
        }
    }
    mount::discovery::reload_if_active();
}

/// Unmount (or remove if dead) the selected/highlighted mount rows: `Trash`
/// unmounts gracefully, `Delete` forces. Follows the same `no_confirm` pattern
/// as file `Trash`/`Delete`. Views inside a destination are dropped first, so
/// no view keeps watching a volume that is leaving.
pub(crate) fn handle_mounts_unmount(
    state: &mut MMState<'_>,
    force: bool,
    no_confirm: bool,
) {
    let mut row_ids = state
        .map_selected_to_vec(|_, item| item.value())
        .into_iter()
        .flatten()
        .collect::<Vec<u64>>();
    if row_ids.is_empty() {
        return;
    }

    // a custom mount with no destination is not mounted and has no row to
    // remove, and a reported device with nothing mounted has nothing to
    // unmount
    row_ids.retain(|id| {
        mount::MountRegistry::get(*id).is_some_and(|row| match row.strategy {
            mount::MountStrategy::Custom => row.dest.is_some(),
            mount::MountStrategy::External => {
                row.dest.is_some() || row.status != mount::MountStatus::Success
            }
            _ => true,
        })
    });
    if row_ids.is_empty() {
        TOAST::notice(ToastStyle::Normal, "Nothing to unmount");
        return;
    }

    if !no_confirm {
        let rows: Vec<mount::MountRow> = row_ids
            .iter()
            .filter_map(|&id| mount::MountRegistry::get(id))
            .collect();
        if rows.is_empty() {
            return;
        }
        if rows.len() == 1
            && rows[0].strategy == mount::MountStrategy::Custom
            && rows[0].dest.is_some()
            && let Err(err) = mount::custom::validate_unmount(&rows[0].name, force)
        {
            TOAST::notice(ToastStyle::Warning, err.to_string());
            return;
        }
        let all_dead_removable = rows.iter().all(|row| {
            !row.is_live()
                && row.status != mount::MountStatus::Pending
                && row.strategy != mount::MountStrategy::Custom
        });
        let verb = if all_dead_removable {
            "Remove"
        } else if force {
            "Force unmount"
        } else {
            "Unmount"
        };
        let prompt = if rows.len() == 1 {
            Line::from_iter([
                Span::styled(verb, Color::Red),
                Span::raw(format!(" {}?", row_prompt_label(&rows[0]))),
            ])
        } else {
            Line::from_iter([
                Span::styled(verb, Color::Red),
                Span::raw(format!(" {} mounts?", rows.len())),
            ])
        };

        let confirm_action = if force {
            FsAction::Delete(true)
        } else {
            FsAction::Trash(true)
        };
        STORE::set(ConfirmPrompt {
            prompt,
            options: vec![("Yes", 0), ("No", 0)],
            option_handler: Box::new(move |idx| {
                if idx == 0 {
                    GLOBAL::send_action(confirm_action.clone());
                }
            }),
            content: None,
            content_above: false,
            title_in_border: false,
            cursor: if force { 1 } else { 0 },
            scroll: 0,
        });
        GLOBAL::send_action(FsAction::Confirm);
        return;
    }

    state.picker_ui.clear_selections();

    let mut fg_custom = Vec::new();
    let mut bg_ids = Vec::new();
    for row_id in row_ids {
        let Some(row) = mount::MountRegistry::get(row_id) else {
            continue;
        };
        if row.strategy.yields_tui() && row.dest.is_some() {
            match mount::custom::validate_unmount(&row.name, force) {
                Ok(_) => {
                    if let Some(dest) = &row.dest {
                        STACK::remove_within(dest);
                    }
                    fg_custom.push((row_id, force));
                }
                Err(err) => TOAST::notice(ToastStyle::Warning, err.to_string()),
            }
        } else {
            if let Some(dest) = &row.dest {
                STACK::remove_within(dest);
            }
            bg_ids.push(row_id);
        }
    }

    if !bg_ids.is_empty() {
        TASKS::spawn_blocking("unmount", move || {
            unmount_rows_with_feedback(bg_ids.into_iter().map(|id| (id, force)));
        });
    }

    if !fg_custom.is_empty() {
        dispatch_custom_fg(state, PendingCustomOp::Unmount(fg_custom));
    }
}

/// Unmount the volume `mount_point` is on, leaving it first: views inside the
/// volume would outlive it, and the watcher follows the view.
pub(crate) fn handle_unmount_path(
    state: &mut MMState<'_>,
    mount_point: PathBuf,
) {
    // a surviving view is now current, or every view was inside and the
    // placeholder was moved out of the volume
    if STACK::remove_within(&mount_point) {
        fs_reload(state, true, true);
    }

    if let Some(row) = mount::MountRegistry::find_custom_at(&mount_point) {
        dispatch_custom_fg(state, PendingCustomOp::Unmount(vec![(row.id, false)]));
        return;
    }

    TASKS::spawn_blocking("unmount image", move || {
        match mount::unmount(&mount_point) {
            Ok(true) => {
                TOAST::push(
                    ToastStyle::Success,
                    "Unmounted",
                    [short_display(&mount_point, None)],
                );
            }
            Ok(false) => TOAST::notice(ToastStyle::Normal, "Nothing to unmount"),
            Err(err) => TOAST::push(
                ToastStyle::Error,
                "Failed to unmount",
                [Span::raw(format!(
                    "{}: {}",
                    short_display(&mount_point, None).content,
                    error_summary(&err)
                ))],
            ),
        }
        mount::discovery::reload_if_active();
    });
}
