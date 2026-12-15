//! Capability-based action policy and UI tiers.
//!
//! Actions declare the capabilities they need via [`action_capabilities`]. A
//! view narrows the set it supports via
//! [`FsView::supported_capabilities`](crate::run::FsView::supported_capabilities),
//! and the current UI tier supplies the user-facing set. The intersection is
//! converted into a matchmaker action filter by [`build_action_filter`].

use std::sync::Arc;

use bitflags::bitflags;
use matchmaker::{acs, action::Action, message::ActionFilter};

use crate::{lessfilter::Preset, run::FsAction};

bitflags! {
    /// Capability groups gating bindable actions.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Capabilities: u32 {
        const PREVIEW_BASIC = 1 << 0;
        const PREVIEW_FULL = 1 << 1;
        const PICKER_EXTRA = 1 << 2;
        const LESSFILTER = 1 << 3;
        const CLIPBOARD = 1 << 4;
        const DESTRUCTIVE = 1 << 5;
        const NAV = 1 << 6;
        const FS_MUTATE = 1 << 7;
        const EXEC = 1 << 8;
        const VIEWS = 1 << 9;
        const MOUNT_OPS = 1 << 10;
        const MULTI_SELECT = 1 << 11;
    }
}

/// Session-wide capability tier. Ordered from least to most permissive.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Default,
    serde::Serialize,
    serde::Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum UiTier {
    Restricted,
    Basic,
    Standard,
    Locked,
    #[default]
    Full,
}

impl UiTier {
    pub const fn caps(self) -> Capabilities {
        match self {
            Self::Restricted => Capabilities::PREVIEW_BASIC.union(Capabilities::MULTI_SELECT),
            Self::Basic => Self::Restricted
                .caps()
                .union(Capabilities::LESSFILTER)
                .union(Capabilities::CLIPBOARD)
                .union(Capabilities::DESTRUCTIVE),
            Self::Standard => Self::Basic
                .caps()
                .union(Capabilities::PREVIEW_FULL)
                .union(Capabilities::PICKER_EXTRA),
            Self::Locked => Self::Standard
                .caps()
                .union(Capabilities::FS_MUTATE)
                .union(Capabilities::EXEC),
            Self::Full => Capabilities::all(),
        }
    }
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Restricted => "restricted",
            Self::Basic => "basic",
            Self::Standard => "standard",
            Self::Locked => "locked",
            Self::Full => "full",
        }
    }
}

impl std::fmt::Display for UiTier {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// View-specific filter behavior beyond capability gating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewFilterKind {
    #[default]
    Normal,
    Programs,
    Mounts,
}

/// Capabilities required by an action. Empty means the action is always
/// available as long as the view itself allows it.
pub fn action_capabilities(a: &Action<FsAction>) -> Capabilities {
    match a {
        Action::Custom(fa) => match fa {
            FsAction::LessfilterPreview(Preset::Preview, _) => Capabilities::PREVIEW_BASIC,
            FsAction::LessfilterPreview(..) | FsAction::ShowPreview => Capabilities::PREVIEW_FULL,
            FsAction::Lessfilter { .. } => Capabilities::LESSFILTER,
            FsAction::CopyPath | FsAction::CopyFiles | FsAction::Reveal => Capabilities::CLIPBOARD,
            FsAction::Trash(_) | FsAction::Delete(_) => Capabilities::DESTRUCTIVE,
            FsAction::Back | FsAction::Advance => Capabilities::NAV,
            FsAction::New
            | FsAction::NewFolder
            | FsAction::Rename
            | FsAction::Move
            | FsAction::Copy
            | FsAction::Paste(_)
            | FsAction::SetAlias(_)
            | FsAction::Enqueue(_)
            | FsAction::ExecuteQueue(_)
            | FsAction::ClearQueue(..)
            | FsAction::ShowQueue
            | FsAction::PushStash(_) => Capabilities::FS_MUTATE,
            FsAction::ExecutePrompt
            | FsAction::Execute(_)
            | FsAction::ExecuteOrConfirm(_)
            | FsAction::ExecuteWait(_)
            | FsAction::ExecPaged(_)
            | FsAction::ExecInherit(_)
            | FsAction::ExecDetached(_)
            | FsAction::ExecSilent(_)
            | FsAction::CopyCommand(_)
            | FsAction::CopyCommandAsync(_)
            | FsAction::MenuAction(_)
            | FsAction::MenuActionWait(_)
            | FsAction::MenuActionSilent(_)
            | FsAction::MenuActionExecPaged(_) => Capabilities::EXEC,
            FsAction::Find
            | FsAction::Search
            | FsAction::History
            | FsAction::Mounts
            | FsAction::Programs
            | FsAction::ShowViews
            | FsAction::OpenStash(_)
            | FsAction::Stash(_)
            | FsAction::Undo
            | FsAction::Redo
            | FsAction::Jump(_) => Capabilities::VIEWS,
            FsAction::Remount | FsAction::ReloadMounts | FsAction::Unmount(_) => {
                Capabilities::MOUNT_OPS
            }
            // Baseline and internal passthroughs.
            _ => Capabilities::empty(),
        },
        Action::Preview(_)
        | Action::SetPreview(_)
        | Action::SwitchPreview(_)
        | Action::NextPreview
        | Action::PrevPreview
        | Action::TogglePreviewWrap
        | Action::PreviewUp(_)
        | Action::PreviewDown(_)
        | Action::PreviewHalfPageUp
        | Action::PreviewHalfPageDown
        | Action::ExpandPreview(_)
        | Action::ShrinkPreview(_)
        | Action::PreviewHScroll(_)
        | Action::PreviewScroll(_)
        | Action::PreviewJump => Capabilities::PREVIEW_FULL,
        Action::Select
        | Action::Deselect
        | Action::ToggleSelection
        | Action::CycleSelections
        | Action::ClearSelections => Capabilities::MULTI_SELECT,
        Action::ToggleWrap | Action::ToggleHeaderWrap | Action::HScroll(_) | Action::VScroll(_) => {
            Capabilities::PICKER_EXTRA
        }
        Action::Execute(_)
        | Action::ExecuteAsync(_)
        | Action::ExecuteThen(_)
        | Action::ExecuteSilent(_)
        | Action::Become(_)
        | Action::BecomeSilent(_)
        | Action::Store(_) => Capabilities::EXEC,
        Action::Reload(s) | Action::Print(s) if !s.is_empty() => Capabilities::EXEC,
        _ => Capabilities::empty(),
    }
}

/// Whether `a` is permitted under `effective` in `view_kind` (ignoring
/// capability remaps, which the bind filter applies separately).
pub(crate) fn is_action_allowed(
    a: &Action<FsAction>,
    effective: Capabilities,
    view_kind: ViewFilterKind,
) -> bool {
    // Mounts drops FS_MUTATE from its supported set, but still needs the queue
    // overlay when the tier exposes the mount view's capabilities.
    if matches!(a, Action::Custom(FsAction::ShowQueue))
        && view_kind == ViewFilterKind::Mounts
        && effective.intersects(Capabilities::NAV | Capabilities::VIEWS | Capabilities::MOUNT_OPS)
    {
        return true;
    }
    let required = action_capabilities(a);
    required.is_empty() || effective.contains(required)
}

/// Build the matchmaker action filter for `effective` capabilities in
/// `view_kind`. Returns `None` when no filtering is needed.
pub fn build_action_filter(
    effective: Capabilities,
    view_kind: ViewFilterKind,
) -> Option<ActionFilter<FsAction>> {
    if effective == Capabilities::all() && view_kind == ViewFilterKind::Normal {
        return None;
    }

    Some(Arc::new(move |a: &Action<FsAction>| {
        if view_kind == ViewFilterKind::Programs {
            match a {
                Action::Custom(FsAction::Programs) => return Some(acs![]),
                Action::Custom(FsAction::Jump(paths)) if paths.is_empty() => {
                    return Some(acs![]);
                }
                _ => {}
            }
        }

        if !effective.contains(Capabilities::NAV) {
            match a {
                Action::Custom(FsAction::Back) => return Some(acs![Action::BackwardChar]),
                Action::Custom(FsAction::Advance) => return Some(acs![Action::ForwardChar]),
                _ => {}
            }
        }

        if !effective.contains(Capabilities::DESTRUCTIVE) {
            match a {
                Action::Custom(FsAction::Trash(_) | FsAction::Delete(_)) => {
                    return Some(acs![Action::DeleteWord]);
                }
                _ => {}
            }
        }

        if is_action_allowed(a, effective, view_kind) {
            None
        } else {
            Some(acs![])
        }
    }))
}
