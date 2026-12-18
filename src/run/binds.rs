use matchmaker::{
    action::Action,
    bindmap,
    binds::{BindMap, BindMapExt, key},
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

        // JumpOrAdvance
        // --------------------------------
        key!(alt-space) => FsAction::JumpOrAdvance(0),
        key!(ctrl-1) => FsAction::JumpOrAdvance(1),
        key!(ctrl-2) => FsAction::JumpOrAdvance(2),
        key!(ctrl-3) => FsAction::JumpOrAdvance(3),
        key!(ctrl-4) => FsAction::JumpOrAdvance(4),
        key!(ctrl-5) => FsAction::JumpOrAdvance(5),
        key!(ctrl-6) => FsAction::JumpOrAdvance(6),
        key!(ctrl-7) => FsAction::JumpOrAdvance(7),
        key!(ctrl-8) => FsAction::JumpOrAdvance(8),
        key!(ctrl-9) => FsAction::JumpOrAdvance(9),
    )
}
