//! Runtime UI policy state: the session's base tier, the current view's active
//! tier and whether that pane was entered in a non-full tier.

use std::cell::RefCell;
use std::mem::{Discriminant, discriminant};

use crate::run::{
    FsView,
    policy::{Capabilities, UiTier, ViewFilterKind},
    state::GLOBAL,
};

fn filter_kind(view: &FsView) -> ViewFilterKind {
    match view {
        FsView::Programs { .. } => ViewFilterKind::Programs,
        FsView::Mounts { .. } => ViewFilterKind::Mounts,
        _ => ViewFilterKind::Normal,
    }
}

#[derive(Debug, Clone, Copy)]
struct RuntimePolicy {
    base_tier: UiTier,
    active_tier: UiTier,
    entered_non_full: bool,
    last_view_kind: Option<Discriminant<FsView>>,
}

impl RuntimePolicy {
    const fn new() -> Self {
        Self {
            base_tier: UiTier::Full,
            active_tier: UiTier::Full,
            entered_non_full: false,
            last_view_kind: None,
        }
    }
}

thread_local! {
    static RUNTIME: RefCell<RuntimePolicy> = const { RefCell::new(RuntimePolicy::new()) };
    static LAST_FILTER: RefCell<Option<(Capabilities, ViewFilterKind)>> =
        const { RefCell::new(None) };
}

/// Set the session/CLI base tier.
pub fn set_base_tier(tier: UiTier) {
    RUNTIME.with(|r| r.borrow_mut().base_tier = tier);
    reset_for_new_stack();
}

/// Reset per-pane policy state for a freshly initialized view stack while
/// keeping the session base tier.
pub fn reset_for_new_stack() {
    RUNTIME.with(|r| {
        let mut p = r.borrow_mut();
        p.active_tier = p.base_tier;
        p.entered_non_full = p.base_tier != UiTier::Full;
        p.last_view_kind = None;
    });
    LAST_FILTER.with(|cell| *cell.borrow_mut() = None);
}

/// Sync the runtime policy with the current view. Re-enters the tier selection
/// whenever the view kind changes, returning the effective capabilities and the
/// view's filter kind.
pub fn sync_view(view: &FsView) -> (Capabilities, ViewFilterKind) {
    let kind = discriminant(view);
    let view_filter = filter_kind(view);
    RUNTIME.with(|r| {
        let mut p = r.borrow_mut();
        if p.last_view_kind != Some(kind) {
            let entry = if view_filter == ViewFilterKind::Programs {
                p.base_tier.min(GLOBAL::cfg().views.programs.ui_tier)
            } else {
                p.base_tier
            };
            p.active_tier = entry;
            p.entered_non_full = entry != UiTier::Full;
            p.last_view_kind = Some(kind);
        }
        let effective = compute_effective_caps(p.active_tier, view);
        (effective, view_filter)
    })
}

pub fn active_tier() -> UiTier {
    RUNTIME.with(|r| r.borrow().active_tier)
}

pub fn entered_non_full() -> bool {
    RUNTIME.with(|r| r.borrow().entered_non_full)
}

/// Update the current pane's active tier. `entered_non_full` is intentionally
/// untouched so the options overlay keeps exposing the Mode column until the
/// pane is left.
pub fn set_active_tier(tier: UiTier) {
    RUNTIME.with(|r| r.borrow_mut().active_tier = tier);
}

fn compute_effective_caps(
    tier: UiTier,
    view: &FsView,
) -> Capabilities {
    let mut effective = tier.caps() & view.supported_capabilities();
    if tier == UiTier::Restricted && GLOBAL::cfg().interface.no_multi_print {
        effective -= Capabilities::MULTI_SELECT;
    }
    effective
}

fn effective_caps(view: &FsView) -> Capabilities {
    RUNTIME.with(|r| compute_effective_caps(r.borrow().active_tier, view))
}

pub fn effective_caps_current() -> Capabilities {
    crate::run::state::STACK::with_current(effective_caps)
}

/// Record the last applied filter tuple, returning whether it changed.
pub fn filter_changed(
    effective: Capabilities,
    view_kind: ViewFilterKind,
) -> bool {
    LAST_FILTER.with(|cell| {
        let mut last = cell.borrow_mut();
        let next = Some((effective, view_kind));
        if *last == next {
            false
        } else {
            *last = next;
            true
        }
    })
}
