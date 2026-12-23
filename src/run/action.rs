//! note: Action handler.
//! State is managed externally: see [`super::global`] and [`super::thread_local`]

use std::borrow::Cow;
use std::path::PathBuf;

use cba::{
    bait::ResultExt,
    bath::PathExt,
    bring::split::{join_with_single_quotes, split_on_delimiter_with_doubled_escape},
    unwrap,
};
use fist_types::filters::SortOrder;
use matchmaker::{
    acs,
    action::{Action, Actions},
    message::Interrupt,
    nucleo::{Color, Span, Style},
};
use ratatui::style::Stylize;
use ratatui::text::{Line, Text};

use crate::run::state::GLOBAL::db;
use crate::{
    abspath::AbsPath,
    aliases::MMState,
    cli::paths::__home,
    clipboard::{CopyMode, Payload, copy_paths},
    config::{InsertionStrategy, RemoveDbRecordAction, StashViewKind},
    db::DbTable,
    lessfilter::Preset,
    menu::{MenuEvaluationContext, MenuStrategy},
    mount,
    run::{
        item::short_display,
        launch_program,
        mounts::{
            advance_file_mount, advance_mount_row, handle_mounts_unmount, handle_unmount_path,
            in_mounts_view, mounts_accept, pop_mounts_view, reload_mounts_view, remount_selected,
            toggle_mounts_view,
        },
        policy::{ViewFilterKind, is_action_allowed},
        programs_pending_files,
        query_prompt::{enter_prompt, in_prompt, lock_prompt, refresh_prompt},
        queue::{
            BUILTIN_KINDS, QUEUE, QueueKind, QueueSelector, SelectorResult, show_queue_variant,
            validate_queue_kind,
        },
        register::{ExecutionMode, resolve_target},
        reload::{enter_dir_view, enter_programs_view, fs_reload},
        state::{
            AcceptAsPrint, ConfirmStderr, ExecuteHandlerShouldProcessParent, GLOBAL,
            HasExplicitOpener, MenuActionContext, MenuPrompt, MenuPromptTarget, PromptKind,
            PromptLocked, QueueExitConfirmed, STACK, STORE, TASKS, TOAST, ToastStyle,
            context::ActionContext, lessfilter_cfg, menu_actions, sort,
        },
        view::FsView,
    },
    spawn::{Opener, open_wrapped, reveal},
    ui::{
        OverlayId,
        confirm_overlay::ConfirmPrompt,
        menu_overlay::{capture_prompt_target, rename_prompt_for},
    },
    utils::{formatter::has_dest, trash::trash},
};
use fist_types::When;

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
/// See [crate::run::mm_config::default_binds] for the default associated keybinds.
pub enum FsAction {
    // Nav
    // ----------------------------------
    /// Enter a file or directory.
    Advance,
    /// In [FsView::Nav], enter the parent of the current directory.
    /// In other views, enter the parent of the current item.
    Back,
    /// Search in the current directory.
    Find,
    /// Full text search in the current directory.
    Search,
    /// Search your visited directories/files.
    History,
    /// Jump to a directory (or open the jump prompt when empty).
    /// Relative paths are resolved relative to the home directory.
    ///
    /// # Note
    /// The char is emitted instead of jumping if the index is in the prompt.
    Jump(Vec<PathBuf>),
    /// Unmount the volume the given path is mounted from, leaving it first.
    Unmount(PathBuf),
    /// Enter the programs view (launch a program on the pending files). No-op when already in it.
    Programs,

    /// Go back
    Undo,
    /// Go forward
    Redo,

    /// Set or toggle [`PromptLocked`].
    LockPrompt(Option<bool>),
    /// Jump to position N-1 and accept the item there; 0 targets the cwd.
    JumpOrAccept(u8),
    /// Like [`Self::JumpOrAccept`], but advance when already on row N-1; 0 targets the cwd.
    JumpOrAdvance(u8),

    // Display
    // ----------------------------------
    /// Display current filters.
    ShowOptions,
    /// Display keybind help.
    Help,
    /// Display the queue overlay (the pending-files list while in the programs view).
    ShowQueue,
    /// Display the view picker overlay (view types, stashes, and stack navigation).
    ShowViews,
    /// Display the mounts view (toggle when already current).
    Mounts,
    /// Retry mounting the highlighted row in the mounts view without navigating.
    Remount,
    /// Refresh the mounts view when it is currently active.
    ReloadMounts,
    /// Clear the queued operations selected by a queue-kind selector;
    /// `true` skips the confirmation.
    ClearQueue(QueueSelector, bool),
    /// Enqueue current items under the specified queue kind.
    Enqueue(QueueKind),

    // Sort & Filters
    // ----------------------------------
    /// Show available actions on the current item(s).
    ShowMenu,
    /// Toggle the preview/lessfilter context menu.
    ShowPreviewMenu,
    /// Cycle sort order (in database/stash views) or directory/file visibility (in other views).
    CycleFilter,
    /// Set the sort order to the named display label (e.g. `SetSort(count)`).
    SetSort(String),
    /// Toggle between frecency and atime ordering (in database views) or toggle hidden file visibility (in other views).
    ToggleFilter,

    // File actions
    // ----------------------------------
    /// Move file (to the [`QUEUE`] and the system clipboard).
    Move,
    /// Copy file (to the [`QUEUE`] and the system clipboard).
    Copy,
    /// Copy full path.
    CopyPath,
    /// Copy the selected files themselves to the system clipboard, to be
    /// pasted into a file manager.
    CopyFiles,
    /// Reveal the current item in the system file manager: the item is
    /// selected in Finder or Explorer, and its directory is opened elsewhere.
    Reveal,
    /// Create a new file. Paths are relative to the current item's parent.
    New,
    /// Create a new directory. Paths are relative to the current item's parent.
    // todo: lowpri: can also add a config option to compute relative to cwd
    NewFolder,
    /// Set an alias for a file or directory.
    SetAlias(String),
    /// Rename a file or directory.
    Rename,
    /// Delete the file using system trash.
    Trash(bool),
    /// Permanently delete the file.
    Delete(bool),
    /// Internal confirmation action.
    Confirm,
    /// Execute the queued copy, move, and symlink operations into the
    /// current or specified directory.
    Paste(PathBuf),
    /// Execute an action on the current item according [Lessfilter rules](crate::lessfilter::RulesConfig)
    Lessfilter {
        preset: Preset,
        paging: bool, // whether to feed the output to a pager
        header: When,
        #[allow(unused)]
        special: u8,
    },
    /// Preview a file using a preset
    LessfilterPreview(Preset, When),

    // Queue & Stash
    // ----------------------------------
    /// Switch to the named stash view. Empty name = the unnamed stash.
    OpenStash(String),
    /// Add the active items to the named stash.
    PushStash(String),
    /// Add selections (or cwd) to the named stash; when there is nothing
    /// to add, switch to its view instead.
    Stash(String),
    /// Execute the queued operations selected by a queue-kind selector.
    ExecuteQueue(QueueSelector),

    // Execute
    // ----------------------------------
    /// Open the execute bar: the input runs the entered command in the
    /// current directory.
    ExecutePrompt,
    /// Execute a command template formatted against the current item (or the
    /// cwd while the cursor is disabled), waiting for it to exit.
    Execute(String),
    /// Like [`Self::Execute`], but wait for Enter before returning to the TUI
    /// when the command exits non-zero.
    ExecuteOrConfirm(String),
    /// Like [`Self::ExecuteOrConfirm`], but always wait for Enter, regardless
    /// of the command's exit status.
    ExecuteWait(String),
    /// Like [`Self::Execute`], but pipe stdout through the pager.
    ExecPaged(String),
    /// Like [`Self::Execute`], but leave stdin/stdout/stderr inherited instead
    /// of redirecting to the tty.
    ExecInherit(String),
    /// Execute silently (null stdio, no wait) and detached (`.detach()`).
    ExecDetached(String),
    /// Execute silently (null stdio, no wait) without detaching.
    ExecSilent(String),
    /// Page the active preview command.
    ShowPreview,
    /// Execute a command synchronously and copy its stdout to the clipboard.
    CopyCommand(String),
    /// Execute a command in the background and copy its stdout to the clipboard.
    CopyCommandAsync(String),
    /// Execute the lua command of a menu action; the payload is the action
    /// key, looked up in the global config (discriminant 7, waited).
    MenuAction(String),
    /// Execute the lua command of a menu action and wait for Enter before redrawing;
    /// the payload is the action key (discriminant 12, waited with continue prompt).
    MenuActionWait(String),
    /// Execute the lua command of a menu action; the payload is the action's
    /// command itself (discriminant 8, not waited).
    MenuActionSilent(String),
    /// Execute the lua command of a menu action paged; the payload is the
    /// action key, looked up in the global config (discriminant 9, waited,
    /// output paged).
    MenuActionExecPaged(String),

    // Nonbindable
    // ----------------------------------
    SaveInput,
    SetHeader(Option<Text<'static>>),
    Reload,
    /// Apply the current view sort to the worker (also lands pending fill values).
    ReSort,
    /// Leaner re-sort when background size computation completes (preserves HideMetadata).
    ResortSizes,
    /// Switch the Nav view for the given directory to `SortOrder::name` after a
    /// directory scan detects numeric suffixes after the longest common prefix.
    AutoSortName(AbsPath),
    /// Apply off-thread empty-dir probe results and evict newly empty rows.
    ApplyDirStates,
    /// Sync visibility view ← global, then reload (db/rg/vis change) or fill+resort (sort change).
    Refilter,
    /// Accept on the prompt cwd: `true` prints, `false` opens.
    AcceptPrompt(bool),
    Filtering(Option<bool>),
    /// Set status bar text.
    SetStatus(Option<Line<'static>>),
}
// print, accept

impl FsAction {
    // #[inline]
    // fn unchecked_jump(p: AbsPath) -> Self {
    //     Self::Jump(p.into(), Some('\0'))
    // }
    #[inline]
    pub fn set_header(p: impl Into<Option<Text<'static>>>) -> Self {
        Self::SetHeader(p.into())
    }

    pub fn new_lessfilter(
        preset: Preset,
        paging: bool,
    ) -> Self {
        Self::Lessfilter {
            preset,
            paging,
            header: When::Auto,
            special: Default::default(),
        }
    }
}

// --------- HELPERS ------------

// -------------------- ALIASER ------------------------------------

// note: since this happens before the batch process of actions, we do not support chaining custom actions
// i.e. "current" saved inputs in chained actions, or consecutive nav actions

// todo: get rid of aliaser for effects
/// Print-vs-open flavor of an accept keypress: `alt_accept` flips the plain
/// accept to print, and the programs view always keeps the open flavor.
fn accept_print_flavor(is_print: bool) -> bool {
    (GLOBAL::cfg().interface.alt_accept ^ is_print) && !STACK::in_programs()
}

/// Whether an open-flavor accept in the current view would invoke the platform
/// system opener without a desktop session, and should remap to `Advance`.
fn remap_system_open_to_advance() -> bool {
    !STACK::in_programs()
        && !STORE::contains::<HasExplicitOpener>()
        && !crate::lessfilter::has_desktop_session()
}

/// Open `path` with the detached system opener and record the visit.
pub(crate) fn system_open(path: AbsPath) {
    let path = path.inner().into();
    TASKS::spawn("open", async move {
        let conn = unwrap!(db().get_conn(crate::db::DbTable::dirs).await.ok());
        open_wrapped(Some(conn), Opener::system_detached(), &[path])
            .await
            ._elog();
    });
}

/// Launch the highlighted program on the programs view's pending files without exiting the TUI.
/// When pending files were stored and a previous pane exists, steps backwards in the stack.
pub(crate) fn launch_program_in_place(state: &mut MMState<'_>) {
    let Some(prog) = state.current_raw() else {
        return;
    };
    let Some(files) = programs_pending_files() else {
        return;
    };
    let has_files = !files.is_empty();
    let display = match &prog.tail {
        Ok([_, name]) if !name.is_empty() => Span::raw(name.clone()),
        _ => short_display(&prog.path, prog.kind()),
    };
    let prog_path = prog.path.clone();
    TASKS::spawn("open program", async move {
        launch_program(prog_path, &files).await._elog();
    });
    if has_files {
        let (content, index) = state.get_content_and_index();
        STACK::save_input(content, index);
        if STACK::stack_prev() {
            fs_reload(state, true, true);
        }
    }
    TOAST::push(ToastStyle::Normal, "Opened", [display]);
}

/// Session-ending actions (accepts and quits) funnel through here: while queue
/// operations are in flight, stage the quit-anyway confirmation instead and run
/// `on_yes` (re-dispatching the intercepted action) when the user answers Yes.
/// Returns whether the action was intercepted.
fn confirm_queue_exit(on_yes: impl FnOnce() + 'static) -> bool {
    if STORE::take::<QueueExitConfirmed>().is_some() {
        return false;
    }
    let started = QUEUE::started_len();
    if started == 0 {
        return false;
    }
    let prompt = Line::from_iter([
        Span::styled("Quit", Color::Red),
        Span::raw(format!(
            " with {started} queue {} in flight?",
            if started == 1 {
                "operation"
            } else {
                "operations"
            }
        )),
    ]);
    STORE::set(ConfirmPrompt {
        prompt,
        options: vec![("Yes", 0), ("No", 0)],
        option_handler: Box::new(move |idx| {
            if idx == 0 {
                STORE::set(QueueExitConfirmed);
                on_yes();
            }
        }),
        content: None,
        content_above: false,
        title_in_border: false,
        cursor: 1, // default to No
        scroll: 0,
    });
    GLOBAL::send_action(FsAction::Confirm);
    true
}

/// Whether the cursor cannot be resolved to an item the formatter can act on:
/// an empty cursor with a live picker, or an item without a destination.
/// Actions that leave the TUI bail on these instead of running the exit dance.
fn cursor_undetermined(state: &MMState<'_>) -> bool {
    if state.current_raw().is_none() && !state.picker_ui.results.cursor_disabled() {
        return true;
    }
    state
        .current_raw()
        .is_some_and(|item| !state.picker_ui.results.cursor_disabled() && !has_dest(item))
}

fn is_custom_passthrough(fa: &FsAction) -> bool {
    matches!(
        fa,
        FsAction::Reload
            | FsAction::ReloadMounts
            | FsAction::ReSort
            | FsAction::ResortSizes
            | FsAction::AutoSortName(_)
            | FsAction::ApplyDirStates
            | FsAction::Refilter
            | FsAction::SaveInput
            | FsAction::SetHeader(_)
            | FsAction::Filtering(_)
            | FsAction::SetStatus(_)
    )
}

/// Fallback [`matchmaker::ui::OverlayEffect`] for actions an overlay did not
/// handle itself: passes background/internal updates through to
/// [`fsaction_handler`] instead of swallowing them.
pub fn overlay_fallback(action: &Action<FsAction>) -> matchmaker::ui::OverlayEffect {
    let passthrough = match action {
        Action::Custom(fa) => is_custom_passthrough(fa),
        Action::Redraw
        | Action::NextPreview
        | Action::PrevPreview
        | Action::Preview(_)
        | Action::Help(_)
        | Action::SetPreview(_)
        | Action::SwitchPreview(_)
        | Action::TogglePreviewWrap
        | Action::PreviewUp(_)
        | Action::PreviewDown(_)
        | Action::ExpandPreview(_)
        | Action::ShrinkPreview(_)
        | Action::PreviewHalfPageUp
        | Action::PreviewHalfPageDown
        | Action::PreviewHScroll(_)
        | Action::PreviewScroll(_)
        | Action::PreviewJump => true,
        _ => false,
    };
    if passthrough {
        matchmaker::ui::OverlayEffect::Passthrough
    } else {
        matchmaker::ui::OverlayEffect::None
    }
}

fn jump_or_accept(
    state: &mut MMState<'_>,
    digit: u8,
    advance_on_same_row: bool,
) -> Actions<FsAction> {
    if state.overlay_index().is_some()
    // in overlay
    {
        acs![Action::Pos(digit.saturating_sub(1) as i32)]
    } else if digit == 0
    // 0 -> jump to the cwd; accept it when already locked there
    {
        if in_prompt() && state.picker_ui.results.cursor_disabled() {
            // the cwd lock accepts the cwd, not the disabled list
            // cursor, so take the prompt path directly
            acs![FsAction::AcceptPrompt(accept_print_flavor(false))]
        } else {
            enter_prompt(state);
            acs![]
        }
    } else if in_prompt()
    // in prompt => jump out
    {
        lock_prompt(state, false);
        acs![Action::Pos(digit as i32 - 1)]
    } else if (digit - 1) as u32 == state.picker_ui.results.index() {
        // not in prompt + on pos => accept or advance
        if advance_on_same_row {
            acs![Action::Pos((digit - 1) as i32), FsAction::Advance.into()]
        } else if let Some(actions) = mounts_accept(state) {
            // emitted actions are not re-aliased: the mounts row
            // is resolved here instead of through a second Accept
            actions
        } else {
            let print_flavor = accept_print_flavor(false);
            if !print_flavor && remap_system_open_to_advance() {
                acs![Action::Pos((digit - 1) as i32), FsAction::Advance.into()]
            } else if confirm_queue_exit(|| GLOBAL::send_action(Action::Accept)) {
                // the Pos jump lands before the overlay opens, so the
                // re-dispatched accept picks the same item
                acs![Action::Pos((digit - 1) as i32), FsAction::Confirm.into()]
            } else {
                if print_flavor {
                    STORE::set(AcceptAsPrint);
                }
                acs![Action::Pos((digit - 1) as i32), Action::Accept]
            }
        }
    } else {
        acs![Action::Pos((digit - 1) as i32),]
    }
}

pub fn fsaction_aliaser(
    a: Action<FsAction>,
    state: &mut MMState<'_>,
) -> Actions<FsAction> {
    // overlay state: while an overlay is open, file-navigation binds are
    // redirected to query-editing actions (the overlay owns the input field).
    let raw_input = state.overlay_index().is_some();
    let is_internal = matches!(
        &a,
        Action::Custom(fa) if is_custom_passthrough(fa)
    );

    let result = match a {
        Action::Custom(fa) => match fa {
            // Actions which only trigger when not in the prompt:
            // -------------------------------------------------
            FsAction::Back => {
                if raw_input {
                    acs![Action::BackwardChar]
                } else {
                    acs![Action::Custom(fa)]
                }
            }
            FsAction::Advance => {
                if raw_input {
                    acs![Action::ForwardChar]
                } else {
                    acs![Action::Custom(fa)]
                }
            }

            // The mounts view opts in to a fixed set of actions. Everything
            // else (except internal passthrough updates) is dropped here, so a
            // file action never runs against a mount row's destination
            // directory (or an empty path).
            fa if !raw_input
                && in_mounts_view()
                && !is_custom_passthrough(&fa)
                && !is_action_allowed(
                    &Action::Custom(fa.clone()),
                    crate::run::state::policy::effective_caps_current(),
                    ViewFilterKind::Mounts,
                ) =>
            {
                acs![]
            }

            //  ------------- Overlay aliases --------------
            FsAction::ShowPreviewMenu
                if state.overlay_index() == Some(OverlayId::PreviewMenu.index()) =>
            {
                acs![fa]
            }
            FsAction::ShowPreviewMenu => {
                acs![Action::Overlay(OverlayId::PreviewMenu.index())]
            }
            FsAction::ShowQueue
            | FsAction::ShowOptions
            | FsAction::Confirm
            | FsAction::ShowMenu
                if state.overlay_index().is_some() =>
            {
                acs![fa]
            }
            FsAction::ShowQueue => {
                // the queue overlay in a nav view, the programs view in the programs view
                acs![Action::Overlay(show_queue_variant().index())]
            }
            FsAction::ShowOptions => {
                acs![Action::Overlay(OverlayId::Options.index())]
            }
            FsAction::ShowViews => {
                acs![Action::Overlay(OverlayId::Views.index())]
            }
            FsAction::Confirm => {
                acs![Action::Overlay(OverlayId::Confirm.index())]
            }
            // todo: matchmaker needs to support activating the overlay ourselves so that the activated item is aligned
            FsAction::ShowMenu => {
                if STACK::in_programs() {
                    acs![Action::Overlay(OverlayId::Empty.index())]
                } else if state.picker_ui.current_indexed().is_none() && STACK::cwd().is_none() {
                    acs![]
                } else {
                    acs![Action::Overlay(OverlayId::Menu.index())]
                }
            }
            FsAction::LessfilterPreview(preset, header) => {
                let target_cmd = preset.to_command_string(header, true);
                let main_cmd = Preset::Preview.to_command_string(When::Auto, true);

                if !state.preview_visible() {
                    acs![Action::Preview(target_cmd)]
                } else if target_cmd != main_cmd && state.preview_payload() == &target_cmd {
                    acs![Action::Preview(main_cmd)]
                } else {
                    acs![Action::Preview(target_cmd)]
                }
            }
            // FsAction::Category => {
            //     acs![Action::Overlay(3)]
            // }
            FsAction::JumpOrAccept(digit) => jump_or_accept(state, digit, false),
            FsAction::JumpOrAdvance(digit) => jump_or_accept(state, digit, true),
            _ => acs![fa],
        },
        _ => match a {
            // these can technically be more
            Action::Up(i) => {
                TOAST::clear_sustained();

                if state.overlay_index().is_some() {
                    acs![a]
                } else if state.picker_ui.results.cursor_disabled() {
                    // locked onto the cwd: leave the prompt (unlocks) and move
                    lock_prompt(state, false);
                    if !state.ui.reverse() {
                        acs![a]
                    } else {
                        acs![Action::Up(i.saturating_sub(1))]
                    }
                } else if i as u32 > state.picker_ui.results.index() && !state.ui.reverse() {
                    // going up past the first item: enter the prompt and lock
                    // the active item onto the cwd. Programs views never enter
                    // the prompt — the Up then passes through untouched.
                    if enter_prompt(state) { acs![] } else { acs![a] }
                } else {
                    acs![a]
                }
            }
            Action::Down(i) => {
                TOAST::clear_sustained();

                if state.overlay_index().is_some() {
                    acs![a]
                } else if state.picker_ui.results.cursor_disabled() {
                    // locked onto the cwd: leave the prompt (unlocks) and move
                    lock_prompt(state, false);
                    if state.ui.reverse() {
                        acs![a]
                    } else {
                        acs![Action::Down(i.saturating_sub(1))]
                    }
                } else if i as u32 > state.picker_ui.results.index() && state.ui.reverse() {
                    // mirror of Up: past the last item in reverse mode enters
                    // the prompt and locks onto the cwd (Programs views pass the
                    // Down through untouched)
                    if enter_prompt(state) { acs![] } else { acs![a] }
                } else {
                    acs![a]
                }
            }

            // Accept (enter) and Print("") (alt-enter) share one arm: the
            // print-vs-open decision for list items lives in the make_mm accept hook
            // via AcceptAsPrint, while prompt interactions dispatch AcceptPrompt(print_flavor).
            // Non-empty Print payloads pass through to the interrupt handler untouched.
            Action::Accept | Action::Print(_) => {
                // non-empty Print payloads pass through to the interrupt handler;
                // overlays own accept keys while open
                if matches!(a, Action::Print(ref s) if !s.is_empty())
                    || state.overlay_index().is_some()
                {
                    acs![a]
                } else if let Some(actions) = mounts_accept(state) {
                    // accept leaves the mounts view only for a settled mount
                    actions
                } else {
                    let is_print = matches!(a, Action::Print(_));
                    if is_print && STACK::in_programs() {
                        launch_program_in_place(state);
                        acs![]
                    } else {
                        let print_flavor = accept_print_flavor(is_print);

                        if in_prompt() && state.picker_ui.results.cursor_disabled() {
                            acs![FsAction::AcceptPrompt(print_flavor)]
                        } else if !print_flavor && remap_system_open_to_advance() {
                            acs![FsAction::Advance]
                        } else if confirm_queue_exit(move || {
                            GLOBAL::send_action(if is_print {
                                Action::Print(String::new())
                            } else {
                                Action::Accept
                            })
                        }) {
                            // the emitted accepts end the session: confirm in-flight
                            // queue operations first
                            acs![FsAction::Confirm]
                        } else {
                            if print_flavor {
                                STORE::set(AcceptAsPrint);
                            }
                            acs![Action::Accept]
                        }
                    }
                }
            }

            Action::Reload(s)
                if s.is_empty()
                    && STACK::with_current(|c| matches!(c, FsView::Custom { cmd: None, .. })) =>
            {
                TOAST::msg("Cannot reload streams");
                acs![]
            }

            // an explicit refresh also runs the discovery pass right away
            Action::Reload(s) if s.is_empty() && in_mounts_view() => {
                mount::discovery::trigger_now();
                acs![]
            }

            Action::Quit(code) if state.overlay_index().is_none() => {
                if confirm_queue_exit(move || GLOBAL::send_action(Action::Quit(code))) {
                    acs![FsAction::Confirm]
                } else {
                    acs![a]
                }
            }

            _ => acs![a],
        },
    };

    // Clear any menu action context if this non-internal action was dropped or
    // rewritten away from `Action::Custom`, so it never leaks to a later action.
    if !is_internal && !result.0.iter().any(|act| matches!(act, Action::Custom(_))) {
        STORE::take::<MenuActionContext>();
    }
    result
}

/// Open a menu-hosted prompt: when `menu_ctx` indicates a menu invocation,
/// cancelling returns to the menu list and the menu's snapshotted target is
/// reused; otherwise cancelling closes the overlay.
fn open_menu_prompt(
    state: &mut MMState<'_>,
    prompt: MenuPrompt,
    menu_ctx: Option<&MenuActionContext>,
) {
    let return_menu = menu_ctx.is_some_and(|c| c.from_menu);
    let target = match menu_ctx {
        Some(ctx) => {
            let fallback = capture_prompt_target(state);
            let target = ctx
                .target
                .clone()
                .or_else(|| ctx.targets.first().cloned())
                .or_else(|| ctx.parent.clone())
                .unwrap_or(fallback.target);
            let parent = ctx.parent.clone().unwrap_or(fallback.parent);
            MenuPromptTarget { target, parent }
        }
        None => capture_prompt_target(state),
    };
    let prompt = prompt.target(target).return_menu(return_menu);
    STORE::set_menu_prompt(Some(prompt));
    GLOBAL::send_action(Action::Overlay(OverlayId::Menu.index()));
}

/// Resolve active targets from a menu context if non-empty, otherwise from the
/// live picker selection/cursor (or `cwd` when the cursor is disabled).
fn resolve_active_targets(
    menu_ctx: Option<MenuActionContext>,
    state: &MMState<'_>,
) -> (Vec<AbsPath>, Vec<Span<'static>>) {
    if let Some(ctx) = menu_ctx.filter(|c| !c.targets.is_empty()) {
        let displays = ctx.targets.iter().map(|p| short_display(p, None)).collect();
        (ctx.targets, displays)
    } else if state.picker_ui.results.cursor_disabled() {
        let items: Vec<_> = STACK::cwd().into_iter().collect();
        let displays = items.iter().map(|p| short_display(p, None)).collect();
        (items, displays)
    } else {
        let mut displays = vec![];
        let items = state.map_selected_to_vec(|_, s| {
            displays.push(short_display(&s.path, s.kind()));
            s.path.clone()
        });
        (items, displays)
    }
}

pub fn fsaction_handler(
    a: FsAction,
    state: &mut MMState<'_>,
    context: &mut ActionContext,
) {
    let print_handle = &context.print_handle;
    let menu_ctx = STORE::take::<MenuActionContext>();

    match a {
        FsAction::Reload => {
            STACK::with_current_mut(|p| {
                if let FsView::Custom {
                    cmd: Some(_),
                    watch: true,
                    complete,
                    ..
                } = p
                {
                    complete.store(false, std::sync::atomic::Ordering::SeqCst);
                }
            });
            fs_reload(state, false, false)
        }
        FsAction::ReloadMounts => {
            if in_mounts_view() {
                reload_mounts_view(state);
            }
        }
        // user sets sort => ::Refilter => set_sort_from_view => fill_and_resort => ::ReSort => set_sort_from_view
        // problem: we set global sort to tell what to inject, but rendered sizes may be stale, this is not a big problem as this only
        // conflates mtime/atime, the other sort modes don't depend on the Atomic metadata field.
        FsAction::ReSort => {
            // sort explicitly set: unhide the metadata column (or set HideMetadata if sort is none)
            sort::set_sort_from_view(state, true);
            state.worker_resort();
            state.picker_ui.results.set_dirty();
        }
        FsAction::ResortSizes => {
            if sort::get_sort().order == SortOrder::size
                && STACK::with_current(FsView::sort_order) == SortOrder::size
            {
                state.worker_resort();
                state.picker_ui.results.set_dirty();
            }
        }
        FsAction::AutoSortName(path) => {
            let changed = STACK::with_current_mut(|v| {
                if let FsView::Nav { cwd, sort, .. } = v
                    && *cwd == path
                    && *sort != SortOrder::name
                {
                    *sort = SortOrder::name;
                    true
                } else {
                    false
                }
            });
            if changed {
                sort::set_sort_from_view(state, false);
                state.worker_resort();
                state.picker_ui.results.set_dirty();
            }
        }
        FsAction::ApplyDirStates => {
            use crate::run::item::{DirState, EntryKind};
            use crate::run::state::dir_probe::{ProbeOutcome, take_results};

            let batch = take_results();
            let mut changed = Vec::new();
            for (id, path, outcome) in batch {
                let Some(item) = state.picker_ui.worker.get_by_idx(id) else {
                    continue;
                };
                if item.path != path {
                    continue;
                }
                match outcome {
                    ProbeOutcome::Dropped => item.set_dir_state(DirState::Unknown),
                    ProbeOutcome::DirEmpty(true) => {
                        item.set_dir_state(DirState::Empty);
                        changed.push(id);
                    }
                    ProbeOutcome::DirEmpty(false) => item.set_dir_state(DirState::NonEmpty),
                    ProbeOutcome::Entry { kind, is_empty } => {
                        item.set_kind(kind);
                        if kind.is_dir() {
                            item.set_dir_state(if is_empty {
                                DirState::Empty
                            } else {
                                DirState::NonEmpty
                            });
                            changed.push(id);
                        } else {
                            item.set_dir_state(DirState::Unknown);
                            if kind != EntryKind::File {
                                changed.push(id);
                            }
                        }
                    }
                }
            }
            if !changed.is_empty() {
                state.picker_ui.results.invalidate_rows(changed);
            }
        }
        FsAction::Refilter => {
            // db/rg views
            // order via SQL/rg, so a reload is required; everything
            // else fills metadata and dispatches ReSort.
            if STACK::with_current(FsView::is_externally_sorted) {
                fs_reload(state, false, false);
            } else {
                sort::fill_then_resort(state);
            }
        }
        FsAction::SaveInput => {
            let (content, index) = (
                state.picker_ui.query.input(),
                state.picker_ui.results.index(),
            );
            log::debug!("Saved: {content}, {index}");
            STACK::save_input(content, index);
        }
        FsAction::SetHeader(text) => {
            if let Some(text) = text {
                state.picker_ui.header.set(text);
            } else {
                state.picker_ui.header.clear(true);
            }
        }
        FsAction::Filtering(s) => {
            if let Some(s) = s {
                state.picker_ui.filtering = s
            } else {
                state.picker_ui.filtering = !state.picker_ui.filtering
            };
        }
        FsAction::SetStatus(s) => state.picker_ui.status.set(s),
        FsAction::LockPrompt(enter) => {
            lock_prompt(state, enter.unwrap_or(!STORE::contains::<PromptLocked>()));
        }
        FsAction::Find => {
            // save input
            let (content, index) = state.get_content_and_index();
            STACK::save_input(content, index);

            // view
            let view = FsView::new_fd(STACK::_cwd(), Default::default(), STACK::visibility())
                .set_initial_sort();

            // don't push if same view: changes in filter/vis already should be the ones to responsible for that (todo?)
            // todo: there is a problem
            if STACK::with_current(|p| *p == view) {
                fs_reload(state, false, false);
            } else {
                STACK::push(view);
                fs_reload(state, true, false);
            }

            // not this because this erases current settings when the intutive behavior is to just reload
            // if STACK::set_or_push(view) {
            //     prepare_prompt(state);
            //     fs_reload(state, true);
            // } else {
            //     fs_reload(state, false);
            // }
        }

        FsAction::History => {
            // save input
            let (content, index) = state.get_content_and_index();
            STACK::save_input(content, index);

            let _ = STACK::swap_history();

            fs_reload(state, true, false);
        }

        FsAction::Search => {
            if STACK::with_current_mut(|x| match x {
                FsView::Search {
                    filtering,
                    patterns,
                    input,
                    is_initial,
                    ..
                } => {
                    *filtering = !*filtering;

                    // update state -> UI
                    let new_input = if *filtering {
                        // entering filter:
                        // restore from input
                        input.0.clone()
                    } else {
                        // entering rg:

                        // save query
                        input.0 = state.picker_ui.query.input();
                        // set picker.input to previous patterns
                        join_with_single_quotes(patterns)
                    };
                    state.picker_ui.query.set(new_input, u16::MAX);

                    // the hook updates UI from state when is_new and vv. Here we don't want to update other UI config parts, but we do want to update UI -> state, so we repeat that here and set initial to true as a marker telling the reload hook to skip state -> UI. Technically this marker is not necessary but it's more logical.
                    *is_initial.borrow_mut() = true;

                    true
                }
                _ => false,
            }) {
                fs_reload(state, false, false);
            } else {
                // save input
                let (content, index) = state.get_content_and_index();
                STACK::save_input(content, index);

                let [one_line, fixed_strings] = [
                    GLOBAL::cfg().views.search.one_line,
                    GLOBAL::cfg().views.search.fixed_strings,
                ];

                let cwd = STACK::_cwd();

                let paths = if state.selections().is_empty() {
                    vec![]
                } else {
                    state.map_selected_to_vec(|_i, x| x.path.inner())
                };

                let query = String::new();
                let filtering = false;

                let context = Default::default();
                let case = Default::default();

                let view = FsView::new_rg(
                    cwd,
                    Default::default(),
                    STACK::visibility(),
                    //
                    paths,
                    query,
                    vec![],
                    filtering,
                    //
                    context,
                    case,
                    one_line,
                    fixed_strings,
                    vec![],
                )
                .set_initial_sort();
                STACK::push(view);
                fs_reload(state, true, false);
            }
        }

        FsAction::Programs => {
            // menu-invoked Programs action reuses the menu's snapshotted targets;
            // the keybind uses the live selection/cursor (or cwd when cursor-disabled).
            let files = if let Some(ctx) = menu_ctx.filter(|c| !c.targets.is_empty()) {
                ctx.targets
            } else if state.picker_ui.results.cursor_disabled() {
                STACK::cwd().into_iter().collect()
            } else {
                state.map_selected_to_vec(|_, item| item.path.clone())
            };

            enter_programs_view(state, files);
        }

        FsAction::Undo => {
            // save input
            let (content, index) = state.get_content_and_index();
            STACK::save_input(content, index);

            // adjust stack
            if STACK::stack_prev() {
                fs_reload(state, true, true);
            };
        }
        FsAction::Redo => {
            // save input
            let (content, index) = state.get_content_and_index();
            STACK::save_input(content, index);

            // adjust stack
            if STACK::stack_next() {
                fs_reload(state, true, true);
            };
        }

        FsAction::Jump(paths) => {
            if paths.is_empty() {
                open_menu_prompt(state, MenuPrompt::new(PromptKind::Jump), menu_ctx.as_ref());
                return;
            }

            let cwd = STACK::cwd().and_then(|p| p.canonicalize().ok());

            let canonical = |p: &std::path::Path| p.abs(__home()).canonicalize().ok();

            let idx = if cwd.is_some() {
                paths
                    .iter()
                    .position(|p| canonical(p) == cwd)
                    .map(|i| (i + 1) % paths.len())
                    .unwrap_or(0)
            } else {
                0
            };

            let target_path = paths[idx].abs(__home());

            if target_path.is_dir() {
                let abs_target = AbsPath::new_unchecked(target_path);
                if Some(&abs_target) != STACK::cwd().as_ref() {
                    enter_dir_view(state, abs_target);
                }
            } else {
                TOAST::msg(vec![
                    Span::styled(target_path.to_string_lossy().to_string(), Color::Red),
                    Span::raw(" is not a valid directory!"),
                ]);
            }
        }
        FsAction::Unmount(mount_point) => handle_unmount_path(state, mount_point),
        FsAction::Back => {
            if in_mounts_view() {
                pop_mounts_view(state);
                return;
            }
            // If Nav, go to the parent of the cwd, otherwise go to the parent of the current item

            let mut current = if let Some(p) = STACK::nav_cwd() {
                p
            } else {
                unwrap!(state.current_raw().map(|x| x.path.clone()))
            };

            if !GLOBAL::cfg().interface.allow_enter_unzip_directory
                && let Some(archive) = mount::MountRegistry::source_of(current.as_path())
            {
                current = AbsPath::new_unchecked(archive);
            }

            let Some(path) = current.parent().map(AbsPath::new_unchecked) else {
                TOAST::notice(ToastStyle::Error, "No parent directory".to_string());
                return;
            };

            // save current for lookup
            STORE::set(current);
            // view
            enter_dir_view(state, path);
        }

        FsAction::Advance => {
            // mounts rows carry the registry id, not a path to enter
            if in_mounts_view() {
                if let Some(id) = state.current_raw().and_then(|item| item.value()) {
                    advance_mount_row(state, id);
                }
                return;
            }

            let Some(item) = state.current_raw() else {
                return;
            };
            let path = item.path.clone();

            if path.is_dir() {
                // view
                enter_dir_view(state, path);
            } else if path.exists() {
                // Mounting or navigating away from the file counts as a visit;
                // the edit fallback records through lessfilter's tracked preset.
                let is_file = path.is_file();
                let record_source = || {
                    if is_file {
                        db().bump_path(false, path.clone());
                    }
                };

                if is_file && advance_file_mount(state, &path, record_source) {
                    return;
                }

                // todo: specialized
                let template = GLOBAL::cfg().interface.advance_command.clone();
                state.set_interrupt(Interrupt::Execute, template);
            }
        }

        // File actions
        // --------------------------------
        // the active item is the cwd while cursor_disabled
        FsAction::Move => {
            let (items, toast_vec) = resolve_active_targets(menu_ctx, state);
            if !items.is_empty() {
                let cb_vec: Vec<_> = items.iter().map(|p| p.inner()).collect();
                QUEUE::enqueue("move".into(), items);
                TOAST::SUSTAINED.push(ToastStyle::Normal, "Move", toast_vec);
                if let Some(payload) = copy_payload(CopyMode::Cut) {
                    copy_paths(cb_vec, payload, false);
                }
            };
        }
        FsAction::Copy => {
            let (items, toast_vec) = resolve_active_targets(menu_ctx, state);
            if !items.is_empty() {
                let cb_vec: Vec<_> = items.iter().map(|p| p.inner()).collect();
                QUEUE::enqueue("copy".into(), items);
                TOAST::SUSTAINED.push(ToastStyle::Normal, "Copied", toast_vec);
                if let Some(payload) = copy_payload(CopyMode::Copy) {
                    copy_paths(cb_vec, payload, false);
                }
            };
        }

        // Toggle the mounts view: entering it from elsewhere saves the input;
        // pressing it again leaves.
        FsAction::Mounts => toggle_mounts_view(state),

        // Switch to the named stash view; does not add paths — adding the
        // selection is `PushStash`.
        FsAction::OpenStash(name) => {
            let (content, index) = state.get_content_and_index();
            STACK::save_input(content, index);
            // a same-variant current view is replaced in place, which
            // also covers switching between stash names
            STACK::set_or_push(FsView::new_stash(name).set_initial_sort());
            fs_reload(state, true, false);
        }

        // Add the selection (or cwd) to the named stash (no view switch);
        // the db task reloads afterwards only when this stash view was
        // current at the time of stashing.
        FsAction::PushStash(name) => {
            let (items, toast_vec) = resolve_active_targets(menu_ctx, state);
            if items.is_empty() {
                return;
            }

            let reload = STACK::with_current(
                |p| matches!(p, FsView::Stash { stash_name, .. } if stash_name == &name),
            );
            db_stash(name.clone(), items, reload);

            let prefix = if name.is_empty() {
                "Stashed: ".to_string()
            } else {
                format!("Stashed to {name}: ")
            };
            let mut line = Line::from(vec![Span::styled(prefix, ToastStyle::Normal)]);
            line.spans.extend(toast_vec);
            TOAST::msg(line);
        }

        // Add the selection to the named stash; with nothing selected,
        // switch to its view instead.
        FsAction::Stash(name) => {
            let (items, toast_vec) = if let Some(ctx) = menu_ctx.filter(|c| !c.targets.is_empty()) {
                let toast_vec = ctx.targets.iter().map(|p| short_display(p, None)).collect();
                (ctx.targets, toast_vec)
            } else if !state.selections().is_empty() {
                let mut toast_vec = vec![];
                let items = state.map_selections_to_vec(|_, s| {
                    toast_vec.push(short_display(&s.path, s.kind()));
                    s.path.clone()
                });
                (items, toast_vec)
            } else if state.picker_ui.results.cursor_disabled() {
                let mut toast_vec = vec![];
                let items = STACK::cwd()
                    .into_iter()
                    .inspect(|p| toast_vec.push(short_display(p, None)))
                    .collect::<Vec<_>>();
                (items, toast_vec)
            } else {
                let (content, index) = state.get_content_and_index();
                STACK::save_input(content, index);
                // already on this stash view: go back instead of re-entering
                let on_this_stash = STACK::with_current(
                    |p| matches!(p, FsView::Stash { stash_name, .. } if stash_name == &name),
                );
                if on_this_stash {
                    if STACK::stack_prev() {
                        fs_reload(state, true, true);
                    }
                } else {
                    STACK::set_or_push(FsView::new_stash(name).set_initial_sort());
                    fs_reload(state, true, false);
                }
                return;
            };

            let reload = STACK::with_current(
                |p| matches!(p, FsView::Stash { stash_name, .. } if stash_name == &name),
            );
            db_stash(name.clone(), items, reload);

            let prefix = if name.is_empty() {
                Cow::Borrowed("Stashed")
            } else {
                Cow::Owned(format!("Stashed to {name}"))
            };
            TOAST::push(ToastStyle::Normal, prefix, toast_vec);
            state.clear_selections();
            state.picker_ui.results.set_dirty();
        }

        FsAction::Trash(no_confirm) => {
            // mount rows unmount (or drop dead rows); there is no path to send to the trash
            if in_mounts_view() {
                handle_mounts_unmount(state, false, no_confirm);
                return;
            }

            let (stash_name, history_table) = STACK::with_current(|p| match p {
                FsView::Stash { stash_name, .. } => (Some(stash_name.clone()), None),
                FsView::Files { .. } => (None, Some(DbTable::files)),
                FsView::Folders { .. } => (None, Some(DbTable::dirs)),
                FsView::Programs { .. } => (None, Some(DbTable::programs)),
                _ => (None, None),
            });
            let is_db_view = stash_name.is_some() || history_table.is_some();

            let items: Vec<PathBuf> =
                if let Some(ctx) = menu_ctx.as_ref().filter(|c| !c.targets.is_empty()) {
                    ctx.targets.iter().map(|p| p.inner()).collect()
                } else {
                    state.map_selected_to_vec(|_, s| s.path.inner())
                };

            if items.is_empty() {
                return;
            }

            if is_db_view
                && GLOBAL::cfg().interface.remove_db_record_action == RemoveDbRecordAction::Trash
            {
                handle_db_record_removal(
                    stash_name,
                    history_table,
                    items,
                    no_confirm,
                    FsAction::Trash(true),
                    menu_ctx,
                );
                return;
            }

            let no_yes_default = is_db_view;

            if !no_confirm {
                let prompt = if items.len() == 1 {
                    Line::from_iter([
                        Span::styled("Trash", Color::Red),
                        Span::raw(format!(
                            " {}?",
                            short_display(&AbsPath::new_unchecked(&items[0]), None)
                        )),
                    ])
                } else {
                    Line::from_iter([
                        Span::styled("Trash", Color::Red),
                        Span::raw(format!(" {} items?", items.len())),
                    ])
                };

                let confirm_ctx = menu_ctx.clone();
                STORE::set(ConfirmPrompt {
                    prompt,
                    options: vec![("Yes", 0), ("No", 0)],
                    option_handler: Box::new(move |idx| {
                        if idx == 0 {
                            if let Some(ctx) = confirm_ctx {
                                STORE::set(ctx);
                            }
                            GLOBAL::send_action(FsAction::Trash(true));
                        }
                    }),
                    content: None,
                    content_above: false,
                    title_in_border: false,
                    // never default to Yes on the db-backed views
                    cursor: if no_yes_default { 1 } else { 0 },
                    scroll: 0,
                });
                GLOBAL::send_action(FsAction::Confirm);
                return;
            }

            // not heavy computationally, but still blocking...
            TASKS::spawn_blocking("trash", || {
                for path in items {
                    match trash(&path) {
                        Ok(()) => {
                            TOAST::push(
                                ToastStyle::Success,
                                "Trashed",
                                [short_display(&path, None)],
                            );
                        }
                        Err(e) => {
                            log::error!("Failed to trash {}: {e}", path.to_string_lossy());
                            TOAST::push(
                                ToastStyle::Error,
                                "Failed to trash",
                                [short_display(&path, None)],
                            );
                        }
                    }
                }
            });
        }
        FsAction::Delete(no_confirm) => {
            // mount rows force-unmount (or drop dead rows); never delete files on disk
            if in_mounts_view() {
                handle_mounts_unmount(state, true, no_confirm);
                return;
            }

            let (stash_name, history_table) = STACK::with_current(|p| match p {
                FsView::Stash { stash_name, .. } => (Some(stash_name.clone()), None),
                FsView::Files { .. } => (None, Some(DbTable::files)),
                FsView::Folders { .. } => (None, Some(DbTable::dirs)),
                FsView::Programs { .. } => (None, Some(DbTable::programs)),
                _ => (None, None),
            });
            let is_db_view = stash_name.is_some() || history_table.is_some();

            let items: Vec<PathBuf> =
                if let Some(ctx) = menu_ctx.as_ref().filter(|c| !c.targets.is_empty()) {
                    ctx.targets.iter().map(|p| p.inner()).collect()
                } else {
                    state.map_selected_to_vec(|_, s| s.path.inner())
                };

            if items.is_empty() {
                return;
            }

            if is_db_view
                && GLOBAL::cfg().interface.remove_db_record_action == RemoveDbRecordAction::Delete
            {
                handle_db_record_removal(
                    stash_name,
                    history_table,
                    items,
                    no_confirm,
                    FsAction::Delete(true),
                    menu_ctx,
                );
                return;
            }

            if !no_confirm {
                let prompt = if items.len() == 1 {
                    Line::from_iter([
                        Span::styled("Permanently delete", Color::Red),
                        Span::raw(format!(
                            " {}?",
                            short_display(&AbsPath::new_unchecked(&items[0]), None)
                        )),
                    ])
                } else {
                    Line::from_iter([
                        Span::styled("Permanently delete", Color::Red),
                        Span::raw(format!(" {} items?", items.len())),
                    ])
                };

                let confirm_ctx = menu_ctx.clone();
                STORE::set(ConfirmPrompt {
                    prompt,
                    options: vec![("Yes", 0), ("No", 0)],
                    option_handler: Box::new(move |idx| {
                        if idx == 0 {
                            if let Some(ctx) = confirm_ctx {
                                STORE::set(ctx);
                            }
                            GLOBAL::send_action(FsAction::Delete(true));
                        }
                    }),
                    content: None,
                    content_above: false,
                    title_in_border: false,
                    cursor: 1, // Default to No
                    scroll: 0,
                });
                GLOBAL::send_action(FsAction::Confirm);
                return;
            }

            TASKS::spawn("delete", async move {
                // Surface long-running deletes with a persistent progress
                // toast; the size walk runs off-thread so the UI is not
                // blocked while it gathers totals.
                let items_for_size = items.clone();
                let big_delete = tokio::task::spawn_blocking(move || {
                    paths_total_size(&items_for_size) > DELETE_NOTIFY_SIZE
                })
                .await
                .unwrap_or(false);

                if big_delete {
                    TOAST::PERSIST.push(
                        ToastStyle::Info,
                        "Deleting",
                        items.iter().map(|p| short_display(p, None)),
                    );
                }

                for path in items {
                    let result = if path.is_dir() {
                        tokio::fs::remove_dir_all(&path).await
                    } else {
                        tokio::fs::remove_file(&path).await
                    };

                    match result {
                        Ok(()) => {
                            TOAST::push(
                                ToastStyle::Success,
                                "Deleted",
                                [short_display(&path, None)],
                            );
                        }
                        Err(e) => {
                            log::error!("Failed to delete {}: {e}", path.to_string_lossy());
                            TOAST::push(
                                ToastStyle::Error,
                                "Failed to delete",
                                [short_display(&path, None)],
                            );
                        }
                    }

                    if big_delete {
                        TOAST::pop("Deleting", &short_display(&path, None));
                    }
                }
            });
        }
        FsAction::Confirm => {}
        FsAction::CopyPath => {
            let (items, _) = resolve_active_targets(menu_ctx, state);
            let mut paths: Vec<PathBuf> = items.into_iter().map(|p| p.inner()).collect();
            // mounts rows without a destination have no path to copy
            paths.retain(|p| !p.as_os_str().is_empty());

            copy_paths(paths, Payload::Text, true);
        }
        FsAction::CopyFiles => {
            let (items, _) = resolve_active_targets(menu_ctx, state);
            let paths: Vec<PathBuf> = items.into_iter().map(|p| p.inner()).collect();

            copy_paths(paths, Payload::Files(CopyMode::Copy), true);
        }
        FsAction::Reveal => {
            // the item under the cursor, or the cwd when there is none
            let path = menu_ctx
                .and_then(|c| c.target.or_else(|| c.targets.into_iter().next()))
                .or_else(|| resolve_target(state, true))
                .or_else(STACK::cwd)
                .unwrap_or_else(STACK::_cwd);
            TOAST::push(ToastStyle::Normal, "Revealed", [short_display(&path, None)]);
            TASKS::spawn("reveal", async move {
                reveal(&path)._elog();
            });
        }
        FsAction::Paste(dest_base) => {
            let base = if dest_base.is_empty() {
                if let Some(c) = STACK::nav_cwd() {
                    Some(c)
                } else {
                    TOAST::notice(ToastStyle::Normal, "No current directory.");
                    return;
                }
            } else {
                if !dest_base.is_absolute() {
                    TOAST::notice(
                        ToastStyle::Error,
                        format!("{} is not absolute.", dest_base.to_string_lossy()),
                    );
                    return;
                }
                Some(AbsPath::new_unchecked(dest_base))
            };
            match QUEUE::select(&QueueSelector::Builtins, base.as_ref()) {
                SelectorResult::Ready(indices) => QUEUE::dispatch(indices, base),
                SelectorResult::MissingDestination => TOAST::notice(
                    ToastStyle::Error,
                    "Missing destination for the queued items.",
                ),
                SelectorResult::NoItems => TOAST::msg("No items queued."),
            }
        }
        FsAction::ExecuteQueue(selector) => {
            let base = STACK::nav_cwd();
            match QUEUE::select(&selector, base.as_ref()) {
                SelectorResult::Ready(indices) => QUEUE::dispatch(indices, base),
                SelectorResult::MissingDestination => TOAST::notice(
                    ToastStyle::Error,
                    "Missing destination for the queued items.",
                ),
                SelectorResult::NoItems => TOAST::msg("No items queued."),
            }
        }
        FsAction::ClearQueue(selector, no_confirm) => {
            if no_confirm {
                if !QUEUE::clear_selected(&selector) {
                    TOAST::msg("No items queued.");
                }
            } else {
                // report an empty selection without opening the prompt
                if QUEUE::select(&selector, STACK::nav_cwd().as_ref()) == SelectorResult::NoItems {
                    TOAST::msg("No items queued.");
                    return;
                }
                STORE::set(ConfirmPrompt {
                    prompt: Line::from("Clear the queue?"),
                    options: vec![("Yes", 0), ("No", 0)],
                    option_handler: Box::new(move |idx| {
                        if idx == 0 {
                            GLOBAL::send_action(FsAction::ClearQueue(selector.clone(), true));
                        }
                    }),
                    content: None,
                    content_above: false,
                    title_in_border: false,
                    cursor: 1, // Default to No
                    scroll: 0,
                });
                GLOBAL::send_action(FsAction::Confirm);
            }
        }
        FsAction::Enqueue(kind) => {
            if let Err(err) = validate_queue_kind(&kind, Some(menu_actions())) {
                TOAST::notice(ToastStyle::Error, err);
                return;
            }
            let is_builtin = BUILTIN_KINDS.contains(&kind.as_str());
            if is_builtin {
                match kind.as_str() {
                    "move" => {
                        if let Some(ctx) = menu_ctx {
                            STORE::set(ctx);
                        }
                        GLOBAL::send_action(FsAction::Move);
                    }
                    "copy" => {
                        if let Some(ctx) = menu_ctx {
                            STORE::set(ctx);
                        }
                        GLOBAL::send_action(FsAction::Copy);
                    }
                    _ => {
                        let (items, toast_vec) = resolve_active_targets(menu_ctx, state);
                        if !items.is_empty() {
                            QUEUE::enqueue(kind.clone(), items);
                            let label = if kind == "symlink" {
                                "Queued symlink".to_string()
                            } else {
                                format!("Enqueued ({kind})")
                            };
                            TOAST::push(ToastStyle::Normal, label, toast_vec);
                        }
                    }
                }
                return;
            }

            let actions = menu_actions();
            if let Ok((resolved_key, action)) = actions.resolve(&kind) {
                let targets = if let Some(ctx) = menu_ctx.filter(|c| !c.targets.is_empty()) {
                    ctx.targets
                } else {
                    let ctx = MenuEvaluationContext::new(state, lessfilter_cfg());
                    if !ctx.is_applicable(action) {
                        TOAST::notice(
                            ToastStyle::Error,
                            format!(
                                "Conditions not met for action '{}'",
                                actions.short_name(resolved_key)
                            ),
                        );
                        return;
                    }
                    ctx.resolve_targets(action)
                };
                let displays: Vec<Span<'static>> =
                    targets.iter().map(|p| short_display(p, None)).collect();
                match action.strategy {
                    MenuStrategy::QueueBatch(n) => {
                        let n = n.max(1);
                        for chunk in targets.chunks(n) {
                            QUEUE::enqueue(resolved_key.to_string(), chunk.to_vec());
                        }
                    }
                    _ => {
                        QUEUE::enqueue(resolved_key.to_string(), targets);
                    }
                }
                TOAST::push(ToastStyle::Normal, "Queued", displays);
            }
        }
        // filters
        FsAction::CycleFilter => {
            if STACK::with_current(|p| matches!(p, FsView::Search { .. })) {
                let (filtering, fixed) = STACK::with_current(|p| match p {
                    FsView::Search {
                        filtering,
                        fixed_strings,
                        ..
                    } => (*filtering, *fixed_strings),
                    _ => (false, false),
                });
                let (next_fixed, label) = if filtering {
                    let next_fixed = !fixed;
                    (next_fixed, if next_fixed { "fixed" } else { "regex" })
                } else {
                    let query = state.picker_ui.query.input();
                    let single = is_single_search_query(&query);
                    let (next_fixed, next_single) = match (fixed, single) {
                        (false, false) => (true, false),
                        (true, false) => (false, true),
                        (false, true) => (true, true),
                        (true, true) => (false, false),
                    };
                    if next_single != single {
                        let new_query = if next_single {
                            enter_single_search_query(&query)
                        } else {
                            exit_single_search_query(&query)
                        };
                        state.picker_ui.query.set(new_query, u16::MAX);
                    }
                    let label = match (next_fixed, next_single) {
                        (false, false) => "regex",
                        (true, false) => "string",
                        (false, true) => "regex+single",
                        (true, true) => "string+single",
                    };
                    (next_fixed, label)
                };
                STACK::with_current_mut(|p| {
                    if let FsView::Search { fixed_strings, .. } = p {
                        *fixed_strings = next_fixed;
                    }
                });
                let style = Style::new().fg(Color::Yellow);
                TOAST::remove("ordering");
                TOAST::remove("showing");
                TOAST::remove("case");
                TOAST::replace(style, "pattern", Span::raw(label).italic());
                fs_reload(state, false, false);
            } else if STACK::with_current(|p| {
                matches!(
                    p,
                    FsView::Files { .. }
                        | FsView::Folders { .. }
                        | FsView::Programs { .. }
                        | FsView::Stash { .. }
                )
            }) {
                let (sort, db) = STACK::with_current_mut(|p| {
                    let db = matches!(
                        p,
                        FsView::Files { .. } | FsView::Folders { .. } | FsView::Programs { .. }
                    );
                    let sort = p.sort_mut();
                    sort.cycle();
                    (*sort, db)
                });
                let style = Style::new().fg(Color::Yellow);
                let label = match (sort, db) {
                    (SortOrder::none, true) => "frecency",
                    (SortOrder::atime, true) => "recent",
                    (SortOrder::size, true) => "count",
                    (SortOrder::name, true) => "name",
                    (SortOrder::mtime, true) => "mtime",
                    (SortOrder::none, false) => "default",
                    (SortOrder::atime, false) => "atime",
                    (SortOrder::mtime, false) => "mtime",
                    (SortOrder::size, false) => "size",
                    (SortOrder::name, false) => "name",
                };
                TOAST::remove("showing");
                TOAST::replace(style, "ordering", Span::raw(label).italic());
                GLOBAL::send_action(FsAction::Refilter);
            } else {
                let changed = STACK::with_current_mut(|p| {
                    if let Some(vis) = p.vis_mut() {
                        (vis.dirs, vis.files) = match (vis.dirs, vis.files) {
                            (false, false) => (false, true),
                            (false, true) => (true, false),
                            (true, false) => (false, false),
                            (true, true) => {
                                log::error!("Unexpected toggle dirs state");
                                (false, false)
                            }
                        };
                        let style = Style::new().fg(Color::Yellow);
                        TOAST::remove("ordering");
                        let label = if vis.dirs {
                            "dirs"
                        } else if vis.files {
                            "files"
                        } else {
                            "all"
                        };
                        TOAST::replace(style, "showing", Span::raw(label).italic());
                        true
                    } else {
                        false
                    }
                });
                if changed {
                    fs_reload(state, false, false);
                }
            }
            refresh_prompt(state);
        }
        FsAction::ToggleFilter => {
            if STACK::with_current(|p| {
                matches!(
                    p,
                    FsView::Files { .. } | FsView::Folders { .. } | FsView::Programs { .. }
                )
            }) {
                let sort = STACK::with_current_mut(|p| {
                    let sort = p.sort_mut();
                    *sort = match *sort {
                        SortOrder::atime => SortOrder::none,
                        _ => SortOrder::atime,
                    };
                    *sort
                });
                let style = Style::new().fg(Color::Yellow);
                TOAST::remove("showing");
                match sort {
                    SortOrder::none => {
                        TOAST::replace(style, "ordering", Span::raw("frecency").italic())
                    }
                    SortOrder::atime => {
                        TOAST::replace(style, "ordering", Span::raw("recent").italic())
                    }
                    _ => {}
                };
                GLOBAL::send_action(FsAction::Refilter);
            } else if STACK::with_current(|p| {
                matches!(p, FsView::Find { .. } | FsView::Search { .. })
            }) {
                let all = STACK::with_current_mut(|p| {
                    p.vis_mut().map(|vis| {
                        // normalize to default before offering `all`
                        if vis.hidden() || vis.ignore {
                            vis.set_default();
                            false
                        } else {
                            vis.set_all(true);
                            true
                        }
                    })
                });
                if let Some(all) = all {
                    let style = Style::new().fg(Color::Yellow);
                    TOAST::remove("ordering");
                    TOAST::remove("pattern");
                    TOAST::remove("case");
                    TOAST::replace(
                        style,
                        "showing",
                        Span::raw(if all { "all" } else { "default" }).italic(),
                    );
                    fs_reload(state, false, false);
                }
            } else {
                let changed = STACK::with_current_mut(|p| {
                    if let Some(vis) = p.vis_mut() {
                        let style = Style::new().fg(Color::Yellow);
                        TOAST::remove("ordering");
                        if vis.hidden || vis.all() {
                            vis.set_default();
                            TOAST::replace(style, "showing", Span::raw("default").italic())
                            // TOAST::msg(Span::styled("Default filters", style), true);
                        } else {
                            vis.hidden = true;
                            TOAST::replace(style, "showing", Span::raw("hidden").italic())
                            // TOAST::msg(Span::styled("Showing hidden", style), true);
                        }
                        true
                    } else {
                        false
                    }
                });
                if changed {
                    fs_reload(state, false, false);
                }
            }
            refresh_prompt(state);
        }
        FsAction::SetSort(label) => {
            let (db, target) =
                STACK::with_current(|p| (p.uses_sql_sort(), p.sort_for_label(&label)));
            let Some(target) = target else {
                TOAST::replace(
                    Style::new().fg(Color::Yellow),
                    "ordering",
                    Span::raw("unsupported").italic(),
                );
                return;
            };
            let changed = STACK::with_current_mut(|p| {
                let sort = p.sort_mut();
                if *sort == target {
                    false
                } else {
                    *sort = target;
                    true
                }
            });
            if changed {
                TOAST::replace(
                    Style::new().fg(Color::Yellow),
                    "ordering",
                    Span::raw(target.label(db)).italic(),
                );
                GLOBAL::send_action(FsAction::Refilter);
            }
        }
        // ------------------------------------------------------
        // Execute/Accept
        FsAction::Help => {
            // Overlays request help on their own state; this arm handles Help
            // from the main action stream.
            state.discriminant_payload = Some(ExecutionMode::Help.discriminant());
            state.set_interrupt(Interrupt::Execute, String::new());
        }
        FsAction::Lessfilter {
            preset,
            paging,
            header,
            special: _,
        } => {
            if cursor_undetermined(state) {
                return;
            }

            // since in Nav view, Advance is bound to edit cursor item, it's more useful to make the action always edit the menu item.
            if matches!(preset, Preset::Edit)
                && state.current_raw().is_some_and(|x| x.path.is_file())
            {
                STORE::set(ExecuteHandlerShouldProcessParent {});
            }

            // Presets marked for error confirmation have their stderr watched by
            // the execute handler; everything else keeps the terminal to itself.
            if lessfilter_cfg().settings.confirm_errors.contains(&preset) {
                STORE::set(ConfirmStderr);
            }

            let template = preset.to_command_string(header, false);

            if paging {
                state.discriminant_payload = Some(ExecutionMode::Paged.discriminant());
            }

            state.set_interrupt(Interrupt::Execute, template);
        }

        FsAction::ShowPreview => {
            if cursor_undetermined(state) {
                return;
            }
            // the payload set by SetPreview/Help wins over the layout command
            let template = if let Some(Ok(s)) = state.preview_set_payload() {
                s
            } else {
                state.preview_payload().clone()
            };
            if template.is_empty() {
                return;
            }
            state.discriminant_payload = Some(ExecutionMode::Paged.discriminant());
            state.set_interrupt(Interrupt::Execute, template);
        }

        // See the execute handlers in [`crate::run::register::execute`]: the
        // mode is transported in `state.discriminant_payload`, the template
        // stays untouched.
        fa @ (FsAction::Execute(_)
        | FsAction::ExecuteOrConfirm(_)
        | FsAction::ExecuteWait(_)
        | FsAction::ExecPaged(_)
        | FsAction::ExecInherit(_)) => {
            let (mode, template) = match fa {
                FsAction::Execute(t) => (ExecutionMode::Normal, t),
                FsAction::ExecuteOrConfirm(t) => (ExecutionMode::ExecuteOrConfirm, t),
                FsAction::ExecuteWait(t) => (ExecutionMode::ExecuteWait, t),
                FsAction::ExecPaged(t) => (ExecutionMode::Paged, t),
                FsAction::ExecInherit(t) => (ExecutionMode::Inherit, t),
                _ => unreachable!(),
            };
            state.discriminant_payload = Some(mode.discriminant());
            state.set_interrupt(Interrupt::Execute, template);
        }
        FsAction::ExecDetached(template) => {
            state.discriminant_payload = Some(ExecutionMode::Detached.discriminant());
            state.set_interrupt(Interrupt::ExecuteSilent, template);
        }
        FsAction::ExecSilent(template) => {
            state.discriminant_payload = Some(ExecutionMode::Silent.discriminant());
            state.set_interrupt(Interrupt::ExecuteSilent, template);
        }
        FsAction::CopyCommand(template) => {
            state.discriminant_payload = Some(ExecutionMode::Copy.discriminant());
            state.set_interrupt(Interrupt::ExecuteSilent, template);
        }
        FsAction::CopyCommandAsync(template) => {
            state.discriminant_payload = Some(ExecutionMode::Copy.discriminant());
            state.set_interrupt(Interrupt::ExecuteAsync, template);
        }
        // menu action execution: the key is looked up in the global config by
        // the handler (discriminant 7); the silent variant carries the
        // command itself (discriminant 8).
        FsAction::MenuAction(key) => {
            state.discriminant_payload = Some(ExecutionMode::MenuAction.discriminant());
            state.set_interrupt(Interrupt::Execute, key);
        }
        FsAction::MenuActionWait(key) => {
            state.discriminant_payload = Some(ExecutionMode::MenuActionWait.discriminant());
            state.set_interrupt(Interrupt::Execute, key);
        }
        FsAction::MenuActionSilent(command) => {
            state.discriminant_payload = Some(ExecutionMode::LuaCommand.discriminant());
            state.set_interrupt(Interrupt::ExecuteSilent, command);
        }
        FsAction::MenuActionExecPaged(key) => {
            state.discriminant_payload = Some(ExecutionMode::LuaCommandPaged.discriminant());
            state.set_interrupt(Interrupt::Execute, key);
        }

        FsAction::AcceptPrompt(is_print) => {
            if let Some(p) = STACK::nav_cwd() {
                if !is_print && !crate::lessfilter::has_desktop_session() {
                    return;
                }
                // the print flavor always exits; the open flavor only when no
                // selection keeps the session alive
                if (is_print || state.selections().is_empty())
                    && confirm_queue_exit(move || {
                        GLOBAL::send_action(FsAction::AcceptPrompt(is_print))
                    })
                {
                    return;
                }
                if is_print {
                    let s = p.display().to_string();
                    print_handle.push(s);

                    db().bump_path(true, p);

                    state.clear_selections();
                    state.should_quit = true;
                } else {
                    // accepting on nav view prompt opens the displayed directory
                    system_open(p);

                    // this one is conditional unlike the rest
                    if state.selections().is_empty() {
                        state.should_quit = true;
                    }
                }
            } else if let Some(cwd) = STACK::cwd() {
                // explicitly requested the alternate accept
                if is_print && !GLOBAL::cfg().interface.alt_accept {
                    if confirm_queue_exit(move || {
                        GLOBAL::send_action(FsAction::AcceptPrompt(is_print))
                    }) {
                        return;
                    }
                    let s = cwd.display().to_string();
                    print_handle.push(s);

                    db().bump_path(true, cwd);

                    state.clear_selections();
                    state.should_quit = true;
                    return;
                }
                enter_dir_view(state, cwd);
            }
        }

        // Menu actions: they open the menu's input bar for the matching item.
        FsAction::New
        | FsAction::NewFolder
        | FsAction::Rename
        | FsAction::SetAlias(_)
        | FsAction::ExecutePrompt => match a {
            FsAction::ExecutePrompt => {
                // the command runs against the cursor item or the cwd
                if menu_ctx.is_some() || state.current_raw().is_some() || STACK::nav_cwd().is_some()
                {
                    open_menu_prompt(
                        state,
                        MenuPrompt::new(PromptKind::Execute),
                        menu_ctx.as_ref(),
                    );
                }
            }
            FsAction::New => {
                // no support for creating outside of nav
                if menu_ctx.is_some() || state.current_raw().is_some() || STACK::nav_cwd().is_some()
                {
                    open_menu_prompt(state, MenuPrompt::new(PromptKind::New), menu_ctx.as_ref());
                }
            }
            FsAction::NewFolder => {
                // no support for creating outside of nav
                if menu_ctx.is_some() || state.current_raw().is_some() || STACK::nav_cwd().is_some()
                {
                    open_menu_prompt(
                        state,
                        MenuPrompt::new(PromptKind::NewFolder),
                        menu_ctx.as_ref(),
                    );
                }
            }
            FsAction::SetAlias(_) => {
                let in_prompt = STORE::contains::<PromptLocked>();
                if in_prompt || STACK::in_rg() || state.overlay_index().is_some() {
                    return;
                }
                if let Some(item) = state.current_raw() {
                    let prepop_value = item.tail_text().to_string();
                    open_menu_prompt(
                        state,
                        MenuPrompt::new(PromptKind::SetAlias).initial(prepop_value),
                        menu_ctx.as_ref(),
                    );
                }
            }
            FsAction::Rename => {
                // the item under the cursor, or the cwd when the cursor is
                // disabled (prompt mode)
                let Some(target) = menu_ctx
                    .as_ref()
                    .and_then(|c| c.target.clone().or_else(|| c.targets.first().cloned()))
                    .or_else(|| resolve_target(state, true))
                    .or_else(STACK::cwd)
                else {
                    return;
                };
                if target.file_name().is_none() {
                    return;
                }
                open_menu_prompt(state, rename_prompt_for(&target), menu_ctx.as_ref());
            }
            _ => unreachable!(),
        },

        // Retry the highlighted row's mount: the view's discovery refresh
        // shows the outcome, and the view is never left.
        FsAction::Remount => remount_selected(state),
        _ => {
            log::error!("Encountered unreachable {a:?}");
            unreachable!()
        }
    }
}

/// Insert `paths` into the named stash, applying the stash's configured
/// [`InsertionStrategy`] to paths already present. Reloads after completion
/// if reload = true.
fn db_stash(
    name: String,
    paths: Vec<AbsPath>,
    reload: bool,
) {
    let c = GLOBAL::cfg();
    let setting = c.views.stashes.get(&name);
    let (insert, kind) = (
        setting.map(|s| s.insert).unwrap_or_default(),
        setting.map(|s| s.kind).unwrap_or_default(),
    );

    if kind == StashViewKind::Transient {
        for path in paths {
            match insert {
                InsertionStrategy::Duplicate => {
                    crate::run::stash::mem_add(&name, &path);
                }
                InsertionStrategy::Skip => {
                    if !crate::run::stash::mem_has(&name, &path) {
                        crate::run::stash::mem_add(&name, &path);
                    }
                }
                InsertionStrategy::Replace => {
                    // the old entry is removed and the path re-added,
                    // which moves it to the front of the stash (fresh
                    // add time)
                    crate::run::stash::mem_remove(&name, std::slice::from_ref(&path));
                    crate::run::stash::mem_add(&name, &path);
                }
            }
        }
        if reload {
            GLOBAL::send_action(FsAction::Reload);
        }
    } else {
        TASKS::spawn("db stash", async move {
            // prunes/filters missing paths while populating, so inserts
            // go straight to the db
            if let Some(mut conn) = db().get_conn(crate::db::DbTable::stashes).await._elog() {
                for path in paths {
                    match insert {
                        InsertionStrategy::Duplicate => {
                            conn.add_stash_entry(&name, &path).await._elog();
                        }
                        InsertionStrategy::Skip => {
                            let exists = conn
                                .stash_has_entry(&name, &path)
                                .await
                                ._elog()
                                .unwrap_or(false);
                            if !exists {
                                conn.add_stash_entry(&name, &path).await._elog();
                            }
                        }
                        InsertionStrategy::Replace => {
                            // the old entry is removed and the path re-added, which
                            // moves it to the end of the stash (fresh add time)
                            conn.remove_stash_entries(&name, std::slice::from_ref(&path))
                                .await
                                ._elog();
                            conn.add_stash_entry(&name, &path).await._elog();
                        }
                    }
                }
            }
            if reload {
                GLOBAL::send_action(FsAction::Reload);
            }
        });
    }
}

/// Remove `paths` from the named stash, then reload once the removals
/// complete. Used by Trash/Delete inside a stash view.
fn db_stash_remove(
    name: String,
    paths: Vec<PathBuf>,
) {
    let c = GLOBAL::cfg();
    let kind = c
        .views
        .stashes
        .get(&name)
        .map(|s| s.kind)
        .unwrap_or_default();

    if kind == StashViewKind::Transient {
        let paths: Vec<AbsPath> = paths.iter().map(AbsPath::new_unchecked).collect();
        let n = crate::run::stash::mem_remove(&name, &paths);
        TOAST::notice(
            ToastStyle::Success,
            format!("Removed {n} item(s) from stash ({name})"),
        );
        GLOBAL::send_action(FsAction::Reload);
    } else {
        TASKS::spawn("db stash remove", async move {
            let paths: Vec<AbsPath> = paths.iter().map(AbsPath::new_unchecked).collect();
            match db().get_conn(crate::db::DbTable::stashes).await {
                Ok(mut conn) => match conn.remove_stash_entries(&name, &paths).await {
                    Ok(n) => {
                        TOAST::notice(
                            ToastStyle::Success,
                            format!("Removed {n} item(s) from stash ({name})"),
                        );
                    }
                    Err(e) => {
                        log::error!("Error removing stash entries: {e}");
                        TOAST::notice(ToastStyle::Error, "Failed to remove stash entries.");
                    }
                },
                Err(e) => {
                    log::error!("Error getting connection: {e}");
                }
            }
            GLOBAL::send_action(FsAction::Reload);
        });
    }
}

/// The file payload Copy and Move put on the clipboard, when
/// `[interface] copy_files_to_clipboard` / `[interface] move_files_to_clipboard` asks for
/// one: a copy of the files, or a cut when the queue move removes them.
fn copy_payload(mode: CopyMode) -> Option<Payload> {
    let enabled = match mode {
        CopyMode::Copy => GLOBAL::cfg().interface.copy_files_to_clipboard,
        CopyMode::Cut => GLOBAL::cfg().interface.move_files_to_clipboard,
    };
    enabled.then_some(Payload::Files(mode))
}

/// Remove `paths` from the db table backing a history view (files/dirs/programs),
/// then reload once the removals complete. Used by Delete inside a history view.
fn db_remove_history_entries(
    table: DbTable,
    paths: Vec<PathBuf>,
) {
    TASKS::spawn("db remove history", async move {
        let paths: Vec<AbsPath> = paths.iter().map(AbsPath::new_unchecked).collect();
        match db().get_conn(table).await {
            Ok(mut conn) => match conn.remove_entries(&paths).await {
                Ok(n) => {
                    TOAST::notice(
                        ToastStyle::Success,
                        format!("Removed {n} item(s) from history"),
                    );
                }
                Err(e) => {
                    log::error!("Error removing history entries: {e}");
                    TOAST::notice(ToastStyle::Error, "Failed to remove history entries.");
                }
            },
            Err(e) => {
                log::error!("Error getting connection: {e}");
            }
        }
        GLOBAL::send_action(FsAction::Reload);
    });
}

fn handle_db_record_removal(
    stash_name: Option<String>,
    history_table: Option<DbTable>,
    items: Vec<PathBuf>,
    no_confirm: bool,
    confirm_action: FsAction,
    menu_ctx: Option<MenuActionContext>,
) {
    if !no_confirm {
        let remove_from = match (&stash_name, &history_table) {
            (Some(_), _) => Some("stash"),
            (_, Some(_)) => Some("history"),
            _ => None,
        };

        let prompt = match remove_from {
            Some(remove_from) if items.len() == 1 => Line::from_iter([
                Span::styled("Remove", Color::LightRed),
                Span::raw(format!(
                    " {} from {remove_from}?",
                    short_display(&AbsPath::new_unchecked(&items[0]), None)
                )),
            ]),
            Some(remove_from) => Line::from_iter([
                Span::styled("Remove", Color::LightRed),
                Span::raw(format!(" {} items from {remove_from}?", items.len())),
            ]),
            None => return,
        };

        STORE::set(ConfirmPrompt {
            prompt,
            options: vec![("Yes", 0), ("No", 0)],
            option_handler: Box::new(move |idx| {
                if idx == 0 {
                    if let Some(ctx) = menu_ctx {
                        STORE::set(ctx);
                    }
                    GLOBAL::send_action(confirm_action);
                }
            }),
            content: None,
            content_above: false,
            title_in_border: false,
            cursor: 1, // Default to No
            scroll: 0,
        });
        GLOBAL::send_action(FsAction::Confirm);
        return;
    }

    if let Some(name) = stash_name {
        db_stash_remove(name, items);
        return;
    }

    if let Some(table) = history_table {
        db_remove_history_entries(table, items);
    }
}

enum_from_str_display! {
    FsAction;

    units:
    Advance, Back, Find, Search, History, Programs,
    Undo, Redo,
    ShowOptions, Help, ShowQueue, ShowViews, Mounts, Remount,
    ShowMenu, ShowPreviewMenu = PreviewMenu, CycleFilter, ToggleFilter,
    Move, Copy, CopyPath, CopyFiles, Reveal, New, NewFolder, Rename, ExecutePrompt, ShowPreview;

    tuples:
    JumpOrAccept, JumpOrAdvance, SetAlias, Enqueue, SetSort,
    ExecPaged = ExecutePaged, ExecInherit = ExecuteInherit, ExecDetached = ExecuteDetached, ExecSilent = ExecuteSilent, CopyCommand, CopyCommandAsync;

    defaults:
    (Delete, false), (Trash, false), (OpenStash, String::new()), (PushStash, String::new()), (Stash, String::new())
    ;
    options:
    LockPrompt;

    lossy:
    Paste;
}

macro_rules! enum_from_str_display {
                    (
                        $enum:ty;
                        units: $( $unit:ident $(= $ualias:ident)? ),* $(,)?;
                        tuples: $( $tuple:ident $(= $talias:ident)? ),* $(,)?;
                        defaults: $(($default:ident $(= $dalias:ident)?, $default_value:expr)),*;
                        options: $($optional:ident $(= $oalias:ident)?),*;
                        lossy: $( $lossy:ident $(= $lalias:ident)? ),* ;
                    ) => {
                        impl std::fmt::Display for $enum {
                            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                                use $enum::*;
                                match self {
                                    $( $unit => write!(f, stringify!($unit)), )*

                                    $( $tuple(inner) => write!(f, concat!(stringify!($tuple), "({})"), inner), )*

                                    $( $lossy(inner) => {
                                        if inner.is_empty() {
                                            write!(f, stringify!($lossy))
                                        } else {
                                            write!(f, concat!(stringify!($lossy), "({})"), std::ffi::OsString::from(inner).to_string_lossy())
                                        }
                                    }, )*

                                    $( $default(inner) => {
                                        if *inner == $default_value {
                                            write!(f, stringify!($default))
                                        } else {
                                            write!(f, concat!(stringify!($default), "({})"), inner)
                                        }
                                    }, )*

                                    $( $optional(opt) => {
                                        if let Some(inner) = opt {
                                            write!(f, concat!(stringify!($optional), "({})"), inner)
                                        } else {
                                            write!(f, stringify!($optional))
                                        }
                                    }, )*

                                    /* ---------- Manually parsed ---------- */
                                    Jump(paths) => {
                                        if paths.is_empty() {
                                            write!(f, "Jump")
                                        } else {
                                            write!(f, "Jump({})", paths
                                            .iter()
                                            .map(|p| p.to_string_lossy())
                                            .collect::<Vec<_>>()
                                            .join(",")
                                        )
                                    }
                                }
                                ExecuteQueue(selector) => {
                                    if *selector == QueueSelector::All {
                                        write!(f, "ExecuteQueue")
                                    } else {
                                        write!(f, "ExecuteQueue({selector})")
                                    }
                                }
                                ClearQueue(selector, _) => {
                                    if *selector == QueueSelector::All {
                                        write!(f, "ClearQueue")
                                    } else {
                                        write!(f, "ClearQueue({selector})")
                                    }
                                }
                                SaveInput | SetHeader(_) | Reload | ReSort | ResortSizes | AutoSortName(_) | ApplyDirStates | Refilter | AcceptPrompt(_) | Filtering(_) | SetStatus(_) | Confirm | MenuAction(_) | MenuActionWait(_) | MenuActionSilent(_) | MenuActionExecPaged(_) | Unmount(_) | ReloadMounts => Ok(()), // internal
                                Lessfilter { preset, paging, .. } => {
                                    if *paging {
                                        write!(f, "LFPaged({preset})")
                                    } else {
                                        write!(f, "{preset}")
                                    }

                                },
                                Execute(s) => write!(f, "Execute({})", s),
                                ExecuteOrConfirm(s) => write!(f, "ExecuteOrConfirm({})", s),
                                ExecuteWait(s) => write!(f, "ExecuteWait({})", s),

                                LessfilterPreview(p, header) => {
                                    let bang = if matches!(header, When::Always) { "!" } else { "" };
                                    write!(f, "LFPreview({bang}{p})")
                                }

                                /* ------------------------------------- */
                            }
                        }
                    }

                    impl std::str::FromStr for $enum {
                        type Err = String;

                        fn from_str(s: &str) -> Result<Self, Self::Err> {
                            let (name, data) = if let Some(pos) = s.find('(') {
                                if s.ends_with(')') {
                                    (&s[..pos], Some(&s[pos + 1..s.len() - 1]))
                                } else {
                                    (s, None)
                                }
                            } else {
                                (s, None)
                            };

                            match name {
                                $(
                                    n if n.eq_ignore_ascii_case(stringify!($unit))
                                       $(|| n.eq_ignore_ascii_case(stringify!($ualias)))? =>
                                    {
                                        if data.is_some() {
                                            Err(format!("Unexpected data for {}", name))
                                        } else {
                                            Ok(Self::$unit)
                                        }
                                    },
                                )*

                                $(
                                    n if n.eq_ignore_ascii_case(stringify!($tuple))
                                       $(|| n.eq_ignore_ascii_case(stringify!($talias)))? =>
                                    {
                                        let val = data
                                        .ok_or_else(|| format!("Missing data for {}", name))?
                                        .parse()
                                        .map_err(|_| format!("Invalid data for {}", name))?;
                                        Ok(Self::$tuple(val))
                                    },
                                )*

                                $(
                                    n if n.eq_ignore_ascii_case(stringify!($lossy))
                                       $(|| n.eq_ignore_ascii_case(stringify!($lalias)))? =>
                                    {
                                        let d = match data {
                                            Some(val) => val.parse()
                                            .map_err(|_| format!("Invalid data for {}", stringify!($lossy)))?,
                                            None => Default::default(),
                                        };
                                        Ok(Self::$lossy(d))
                                    },
                                )*

                                $(
                                    n if n.eq_ignore_ascii_case(stringify!($default))
                                       $(|| n.eq_ignore_ascii_case(stringify!($dalias)))? =>
                                    {
                                        let d = match data {
                                            Some(val) => val.parse()
                                            .map_err(|_| format!("Invalid data for {}", stringify!($default)))?,
                                            None => $default_value,
                                        };
                                        Ok(Self::$default(d))
                                    },
                                )*

                                $(
                                    n if n.eq_ignore_ascii_case(stringify!($optional))
                                       $(|| n.eq_ignore_ascii_case(stringify!($oalias)))? =>
                                    {
                                        let d = match data {
                                            Some(val) if !val.is_empty() => {
                                                Some(val.parse().map_err(|_| format!("Invalid data for {}", stringify!($optional)))?)
                                            }
                                            _ => None,
                                        };
                                        Ok(Self::$optional(d))
                                    },
                                )*

                                /* ---------- Manually parsed ---------- */
                                "Jump" => {
                                    let Some(values) = data else {
                                        return Ok(Self::Jump(vec![]))
                                    };
                                    let paths = split_on_delimiter_with_doubled_escape(values, ',').iter().map(PathBuf::from).collect();
                                    Ok(Self::Jump(paths))
                                }
                                n if n.eq_ignore_ascii_case("ExecuteQueue") => {
                                    let selector = match data {
                                        None => QueueSelector::All,
                                        Some(val) => val.parse().map_err(|_| format!("Invalid selector for ExecuteQueue: {val}"))?,
                                    };
                                    Ok(Self::ExecuteQueue(selector))
                                }
                                n if n.eq_ignore_ascii_case("ClearQueue") => {
                                    let selector = match data {
                                        None => QueueSelector::All,
                                        Some(val) => val.parse().map_err(|_| format!("Invalid selector for ClearQueue: {val}"))?,
                                    };
                                    Ok(Self::ClearQueue(selector, false))
                                }
                                "Lessfilter" => {
                                    let preset_str = data.ok_or_else(|| "Missing preset for Lessfilter")?;
                                    let preset = preset_str.to_lowercase().parse().map_err(|_| format!("Invalid preset for Lessfilter: {preset_str}"))?;
                                    Ok(FsAction::new_lessfilter(preset, false))
                                }
                                "LFPaged" | "LessfilterPaged" => {
                                    let preset_str = data.ok_or_else(|| "Missing preset for LFPaged")?;
                                    let preset = preset_str.to_lowercase().parse().map_err(|_| format!("Invalid preset for LFPaged: {preset_str}"))?;
                                    Ok(FsAction::new_lessfilter(preset, true))
                                }
                                "LFPreview" | "LessfilterPreview" => {
                                    let preset_str = data.ok_or_else(|| "Missing preset for LFPreview")?;
                                    let (preset_str, header) = match preset_str.strip_prefix('!') {
                                        Some(rest) => (rest, When::Always),
                                        None => (preset_str, When::default()),
                                    };
                                    let preset = preset_str.to_lowercase().parse().map_err(|_| format!("Invalid preset for LFPreview: {preset_str}"))?;
                                    Ok(Self::LessfilterPreview ( preset, header ))
                                }
                                // any preset name parses as Lessfilter with that preset
                                n if data.is_none() && n.to_lowercase().parse::<Preset>().is_ok() => {
                                    let preset: Preset = n.to_lowercase().parse().unwrap_or(Preset::Open);
                                    Ok(FsAction::new_lessfilter(preset, false))
                                }
                                "Execute" | "Exec" => {
                                    let cmd = data.ok_or_else(|| "Missing command for Execute")?;
                                    Ok(Self::Execute(cmd.into()))
                                }
                                "ExecuteOrConfirm" | "ExecOrConfirm" => {
                                    let cmd = data.ok_or_else(|| {
                                        "Missing command for ExecuteOrConfirm"
                                    })?;
                                    Ok(Self::ExecuteOrConfirm(cmd.into()))
                                }
                                // ExecuteWait is not bindable

                                n if n.eq_ignore_ascii_case("show-preview-menu")
                                    || n.eq_ignore_ascii_case("preview-menu") =>
                                {
                                    if data.is_some() {
                                        Err(format!("Unexpected data for {}", name))
                                    } else {
                                        Ok(Self::ShowPreviewMenu)
                                    }
                                }

                                /* ------------------------------------- */

                                _ => Err("".to_string()),
                            }
                        }
                    }
                };
            }
use enum_from_str_display;

/// Deletes whose total size exceeds this threshold are surfaced with a
/// persistent `Deleting:` progress toast. 2 GiB.
const DELETE_NOTIFY_SIZE: u64 = 2 * 1024 * 1024 * 1024;

/// Total on-disk size (bytes) of `paths`, walking directories recursively.
/// Sizes are read through the shared size cache so previously-computed
/// values are reused; paths that cannot be measured count as 0.
fn paths_total_size(paths: &[PathBuf]) -> u64 {
    let cache = sort::dir_size();
    for p in paths {
        cache.add(p);
    }
    cache.wait();
    paths.iter().map(|p| cache.get_path(p).unwrap_or(0)).sum()
}

/// Scan `q` with `split_whitespace_preserve_single_quotes`'s quote/escape rules
/// (`\` consumes the next char; unescaped `'` toggles quote state).
///
/// Returns `(unclosed_open_pos, last_close_end)`, where `unclosed_open_pos` is
/// the byte index of the unclosed `'` (if `q` ends inside a quote) and
/// `last_close_end` is the byte index immediately after the last closing `'`
/// (or `0` if none).
fn scan_search_quotes(q: &str) -> (Option<usize>, usize) {
    let mut open_pos = None;
    let mut last_close_end = 0;
    let mut chars = q.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '\'' => {
                if open_pos.is_some() {
                    open_pos = None;
                    last_close_end = i + 1;
                } else {
                    open_pos = Some(i);
                }
            }
            _ => {}
        }
    }
    (open_pos, last_close_end)
}

/// Whether `q` ends with an unclosed single quote.
fn is_single_search_query(q: &str) -> bool {
    scan_search_quotes(q).0.is_some()
}

/// Open a trailing single quote at the start of the unquoted remainder (after
/// the last closed quote and any following whitespace), leaving earlier quoted
/// terms and `\'` escapes untouched.
fn enter_single_search_query(q: &str) -> String {
    let (open_pos, last_close_end) = scan_search_quotes(q);
    if open_pos.is_some() {
        return q.to_string();
    }
    let rest = &q[last_close_end..];
    let ws_len = rest.len() - rest.trim_start().len();
    let insert_at = last_close_end + ws_len;

    let mut out = String::with_capacity(q.len() + 2);
    out.push_str(&q[..insert_at]);
    if insert_at == q.len() && last_close_end > 0 && ws_len == 0 {
        out.push(' ');
    }
    out.push('\'');
    out.push_str(&q[insert_at..]);
    out
}

/// Remove the trailing unclosed `'` from `q` without altering any `\'` escapes.
fn exit_single_search_query(q: &str) -> String {
    let (Some(open_pos), last_close_end) = scan_search_quotes(q) else {
        return q.to_string();
    };
    let trim_sep = open_pos + 1 == q.len()
        && last_close_end > 0
        && open_pos == last_close_end + 1
        && q.as_bytes()[last_close_end] == b' ';
    let prefix_end = if trim_sep { last_close_end } else { open_pos };

    let mut out = String::with_capacity(q.len() - 1);
    out.push_str(&q[..prefix_end]);
    out.push_str(&q[open_pos + 1..]);
    out
}

#[cfg(test)]
mod search_single_query_tests {
    use super::*;

    #[test]
    fn single_query_remainder_transitions_and_roundtrip() {
        for (input, expected_single) in [
            ("", "'"),
            ("foo bar", "'foo bar"),
            ("'x' y", "'x' 'y"),
            ("'x' y z", "'x' 'y z"),
            ("y 'x'", "y 'x' '"),
            ("'foo bar'", "'foo bar' '"),
            (r"don\'t stop", r"'don\'t stop"),
            (r"foo\", r"'foo\"),
        ] {
            assert!(
                !is_single_search_query(input),
                "expected non-single: {input}"
            );
            let single = enter_single_search_query(input);
            assert_eq!(single, expected_single);
            assert!(is_single_search_query(&single), "expected single: {single}");
            assert_eq!(enter_single_search_query(&single), single);
            assert_eq!(exit_single_search_query(&single), input);
        }

        for (input, expected_exited) in [
            (r"'x \'z\'", r"x \'z\'"),
            ("h 'z", "h z"),
            (r"'h' 'z \' y", r"'h' z \' y"),
        ] {
            assert!(is_single_search_query(input), "expected single: {input}");
            let exited = exit_single_search_query(input);
            assert_eq!(exited, expected_exited);
            assert!(
                !is_single_search_query(&exited),
                "expected non-single: {exited}"
            );
        }
        assert_eq!(
            enter_single_search_query(&exit_single_search_query(r"'h' 'z \' y")),
            r"'h' 'z \' y"
        );
    }
}
