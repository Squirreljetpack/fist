use matchmaker::{
    acs,
    action::Action,
    bindmap,
    binds::{BindMap, BindMapExt, key},
    message::ActionFilter,
};

use crate::lessfilter::Preset;
use fist_types::When;

use super::{FsAction, queue::QueueSelector};

pub fn default_binds() -> BindMap<FsAction> {
    let mut fs = bindmap!(
        // hidden defaults
        key!(shift-up) => Action::PreviewUp(1),
        key!(shift-down) => Action::PreviewDown(1),
        key!(ctrl-'/') => Action::NextPreview,
        key!(ctrl-shift-'/') => Action::PrevPreview,

        // previews (builtin because header is not exposed)
        // ----------------------------------
        // preview
        key!('?') => FsAction::LessfilterPreview(Preset::Preview, When::Auto),
        // Verbose information
        key!(alt - '/') => FsAction::LessfilterPreview(Preset::Info, When::Auto),
        // Quick Look + a header
        key!(alt - shift - '/') => FsAction::LessfilterPreview(Preset::Display, When::Always),
        // Keybind help
        key!(F1) => FsAction::Help,
        key!(ctrl-shift-backspace), key!(shift-cmd-backspace) => FsAction::Delete(false),
    );

    fs.extend_from(BindMap::default_binds());

    fs
}

/// Keep only the low-risk bindings used by `--simple-ui`: navigation,
/// selection, accept/quit, preview control, query editing, help, and JumpOrAccept.
/// File operations and view switching are dropped.
pub fn retain_simple_ui(binds: &mut BindMap<FsAction>) {
    for actions in binds.values_mut() {
        for a in &mut actions.0 {
            match a {
                Action::Custom(FsAction::Trash(_) | FsAction::Delete(_)) => *a = Action::DeleteWord,
                Action::Custom(FsAction::Back) => *a = Action::BackwardChar,
                Action::Custom(FsAction::Advance) => *a = Action::ForwardChar,
                _ => {}
            }
        }
    }
    binds.filter_action(is_simple_ui_action);
}

/// Bindmap filter applied while the programs view is active: drops filesystem
/// creations, renames, transfers, and mount-only actions, and remaps nav/delete
/// actions to query-editing actions unless `allow_nav` is enabled.
pub fn programs_view_action_filter(allow_nav: bool) -> ActionFilter<FsAction> {
    std::sync::Arc::new(move |a: &Action<FsAction>| {
        if !allow_nav {
            match a {
                Action::Custom(FsAction::Back) => return Some(acs![Action::BackwardChar]),
                Action::Custom(FsAction::Advance) => return Some(acs![Action::ForwardChar]),
                Action::Custom(FsAction::Trash(_) | FsAction::Delete(_)) => {
                    return Some(acs![Action::DeleteWord]);
                }
                _ => {}
            }
        }
        if matches!(
            a,
            Action::Custom(
                FsAction::New
                    | FsAction::NewFolder
                    | FsAction::Rename
                    | FsAction::ExecutePrompt
                    | FsAction::Move
                    | FsAction::Copy
                    | FsAction::Paste(_)
                    | FsAction::Remount
                    | FsAction::ReloadMounts
                    | FsAction::Unmount(_)
                    | FsAction::Programs
            )
        ) || matches!(a, Action::Custom(FsAction::Jump(paths)) if paths.is_empty())
        {
            Some(acs![])
        } else {
            None
        }
    })
}

fn is_simple_ui_action(a: &Action<FsAction>) -> bool {
    use Action::*;
    if let Print(s) = a {
        return s.is_empty();
    }
    matches!(
        a,
        Up(_)
            | Down(_)
            | Pos(_)
            | HalfPageUp
            | HalfPageDown
            | HScroll(_)
            | VScroll(_)
            | Select
            | Deselect
            | ToggleSelection
            | CycleSelections
            | ClearSelections
            | Accept
            | Quit(_)
            | Char(_)
            | ForwardChar
            | BackwardChar
            | ForwardWord
            | BackwardWord
            | DeleteChar
            | DeleteWord
            | DeleteLineStart
            | DeleteLineEnd
            | ClearQuery
            | ClearQueryRight
            | ClearQueryLeft
            | QueryPos(_)
            | Preview(_)
            | Help(_)
            | SetPreview(_)
            | SwitchPreview(_)
            | NextPreview
            | PrevPreview
            | TogglePreviewWrap
            | PreviewUp(_)
            | PreviewDown(_)
            | PreviewHalfPageUp
            | PreviewHalfPageDown
            | PreviewJump
            | ExpandPreview(_)
            | ShrinkPreview(_)
            | PreviewHScroll(_)
            | PreviewScroll(_)
            | ToggleWrap
            | Redraw
            | Trace(_)
            | Custom(FsAction::Help)
            | Custom(FsAction::ShowPreview)
            | Custom(FsAction::JumpOrAccept(_))
    )
}

#[allow(unused)]
/// mirrors settings in mm.toml
fn config_as_code() -> BindMap<FsAction> {
    bindmap!(
        // MM
        // ----------------------------------
        key!(right) => Action::ForwardChar,
        key!(left) => Action::BackwardChar,
        key!(tab) => [Action::ToggleSelection, Action::Down(1)],
        key!(alt-enter) => Action::Print("".into()),
        key!(alt-r) => Action::Reload("".to_string()),
        key!(alt-shift-a) => Action::Pos(0),
        key!(alt-shift-e) => Action::Pos(-1),

        // Views
        // ----------------------------------
        key!(shift-right) => FsAction::Advance,
        key!(shift-left) => FsAction::Back,
        key!(ctrl-f) => FsAction::Find,
        key!(ctrl-r) => FsAction::Search,
        key!(ctrl-g) => FsAction::History,
        key!(ctrl-z) => FsAction::Undo,
        key!(alt-z), key!(ctrl-shift-'z') => FsAction::Redo,
        key!(alt-shift-o) => FsAction::Programs,

        // Display
        // ----------------------------------
        key!(ctrl-q), key!(alt-q) => FsAction::ShowQueue,
        key!(ctrl-shift-'q') => FsAction::ClearQueue(QueueSelector::All, false),
        key!(ctrl-u) => Action::ClearQuery,
        key!(ctrl-e), key!(alt-e) => FsAction::ShowMenu,
        // -- options --
        key!(ctrl-o), key!(ctrl-',') => FsAction::ShowOptions,
        key!(ctrl-d) => FsAction::CycleFilter,
        key!(ctrl-s) => FsAction::ToggleFilter,

        // File actions
        // ----------------------------------
        key!(alt-c), key!(ctrl-shift-'c') => FsAction::CopyPath,
        key!(delete) => FsAction::Trash(true),
        key!(shift-delete) => FsAction::Delete(false),
        key!(ctrl-shift-r) => FsAction::Rename,
        key!(ctrl-v) => FsAction::Paste("".into()),

        // these behave the same on the prompt
        key!(ctrl-x) => FsAction::Move,
        key!(ctrl-c) => FsAction::Copy,
        key!(ctrl-n) => FsAction::New,

        // Stash
        // ----------------------------------
        key!(alt-s) => FsAction::PushStash(String::new()),
        key!(alt-shift-s) => FsAction::OpenStash(String::new()),
        key!(alt-b) => FsAction::PushStash("bookmarks".into()),
        key!(alt-shift-b) => FsAction::OpenStash("bookmarks".into()),


        // Execute
        // ----------------------------------
        key!(shift-enter) => FsAction::ShowPreview,
        key!(alt-x) => FsAction::ExecutePrompt,

        // JumpOrAccept
        // --------------------------------
        key!(alt-space) => FsAction::JumpOrAccept(0),
        key!(ctrl-1) => FsAction::JumpOrAccept(1),
        key!(ctrl-2) => FsAction::JumpOrAccept(2),
        key!(ctrl-3) => FsAction::JumpOrAccept(3),
        key!(ctrl-4) => FsAction::JumpOrAccept(4),
        key!(ctrl-5) => FsAction::JumpOrAccept(5),
        key!(ctrl-6) => FsAction::JumpOrAccept(6),
        key!(ctrl-7) => FsAction::JumpOrAccept(7),
        key!(ctrl-8) => FsAction::JumpOrAccept(8),
        key!(ctrl-9) => FsAction::JumpOrAccept(9),
    )
}
