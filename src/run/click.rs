//! Mouse click dispatch: a left click on the query bar focuses the cwd (when
//! `focus_cwd_on_click` is set), while a left click on a results row leaves that
//! focus and clears the toast. A second left click within
//! [`double_click_ms`](crate::config::MouseConfig::double_click_ms)
//! advances into the row, returns a focused prompt to filesystem navigation, or
//! toggles that row's selection when the menu is open. When `mouse.right_click`
//! is set, a right click on a results row opens the context menu (or closes the
//! menu when it is already open), and a double right click system-opens the row
//! and closes the menu. On the query bar a right click opens the views menu
//! when the results cursor is enabled (otherwise the action menu), while a
//! double right click leaves the prompt and opens the current directory with
//! the system opener without leaving the menu open.

use std::time::{Duration, Instant};

use crossterm::event::MouseButton;
use matchmaker::{
    action::Action,
    render::{Click, ClickTarget},
};

use crate::{
    aliases::MMState,
    run::{
        action::{FsAction, launch_program_in_place, system_open},
        policy::Capabilities,
        query_prompt,
        reload::enter_dir_view,
        state::{GLOBAL, STACK, STORE, TOAST, policy},
    },
    ui::OverlayId,
};

/// Dispatch the click resolved by matchmaker, available on the state while the
/// [`Event::Clicked`](matchmaker::message::Event::Clicked) handlers run.
pub fn click_handler(state: &mut MMState<'_>) {
    let Some(click) = state.click().cloned() else {
        return;
    };
    // Clicks inside the menu's own area are consumed by `MenuOverlay::handle_mouse`,
    // and clicks inside the preview menu by `PreviewMenuOverlay::handle_mouse`; when
    // either is open only outside clicks reach here. Every other overlay consumes
    // all mouse input.
    let overlay = state.overlay_index();
    let menu_open = overlay == Some(OverlayId::Menu.index());
    let preview_menu_open = overlay == Some(OverlayId::PreviewMenu.index());
    if overlay.is_some() && !(menu_open || preview_menu_open) {
        return;
    }
    if click.button == MouseButton::Right && !GLOBAL::cfg().mouse.right_click {
        return;
    }
    // click memory spans an open menu so a click on a results row or the query
    // bar can still form a double click with the click that opened the menu
    let double = is_double(&click);
    match (click.button, &click.target) {
        (MouseButton::Left, ClickTarget::Results { row }) => {
            // matchmaker already re-enabled the cursor and jumped it to the
            // row, but the prompt marker would otherwise stay set behind it
            leave_prompt(state);
            if preview_menu_open {
                // Closing consumes the click cleanly; don't additionally
                // dispatch a navigation action in the same batch.
                GLOBAL::send_action(FsAction::ShowPreviewMenu);
            }
            if double {
                if menu_open {
                    if jump_to_row(state, *row) {
                        toggle_selection(state);
                    }
                } else if !preview_menu_open {
                    if STACK::in_programs()
                        && !policy::effective_caps_current()
                            .contains(crate::run::policy::Capabilities::NAV)
                    {
                        launch_program_in_place(state);
                    } else {
                        GLOBAL::send_action(FsAction::Advance);
                    }
                }
            } else {
                TOAST::clear_sustained();
            }
        }
        // the offset only places the query cursor; focus and unfocus ignore it
        (MouseButton::Left, ClickTarget::Query { .. }) => {
            if preview_menu_open {
                GLOBAL::send_action(FsAction::ShowPreviewMenu);
            }
            if !menu_open && !preview_menu_open && double {
                prompt_to_nav(state);
            } else if GLOBAL::cfg().mouse.focus_cwd_on_click {
                query_prompt::enter_prompt(state);
            }
        }
        (MouseButton::Left, ClickTarget::Preview) => {
            if preview_menu_open {
                GLOBAL::send_action(FsAction::ShowPreviewMenu);
            }
        }
        (MouseButton::Right, ClickTarget::Preview) => {
            if preview_menu_open {
                GLOBAL::send_action(FsAction::ShowPreviewMenu);
            } else if menu_open {
                // Close the menu first, then open the preview menu.
                GLOBAL::send_action(FsAction::ShowMenu);
                GLOBAL::send_action(FsAction::ShowPreviewMenu);
            } else {
                GLOBAL::send_action(FsAction::ShowPreviewMenu);
            }
        }
        (MouseButton::Right, ClickTarget::Results { row }) => {
            if preview_menu_open {
                GLOBAL::send_action(FsAction::ShowPreviewMenu);
                leave_prompt(state);
                if double {
                    if jump_to_row(state, *row)
                        && crate::lessfilter::has_desktop_session()
                        && let Some(path) = state.current_raw().map(|item| item.path.clone())
                    {
                        system_open(path);
                    }
                } else {
                    jump_to_row(state, *row);
                    GLOBAL::send_action(Action::Overlay(OverlayId::Menu.index()));
                }
            } else if double {
                leave_prompt(state);
                if jump_to_row(state, *row) {
                    if !crate::lessfilter::has_desktop_session() {
                        GLOBAL::send_action(FsAction::Advance);
                    } else if let Some(path) = state.current_raw().map(|item| item.path.clone()) {
                        system_open(path);
                    }
                }
                if menu_open {
                    GLOBAL::send_action(FsAction::ShowMenu);
                }
            } else if menu_open {
                GLOBAL::send_action(FsAction::ShowMenu);
            } else {
                leave_prompt(state);
                jump_to_row(state, *row);
                GLOBAL::send_action(FsAction::ShowMenu);
            }
        }
        (MouseButton::Right, ClickTarget::Query { .. }) => {
            if preview_menu_open {
                GLOBAL::send_action(FsAction::ShowPreviewMenu);
            }
            if double {
                let in_prompt = query_prompt::in_prompt();
                leave_prompt(state);
                if in_prompt
                    && crate::lessfilter::has_desktop_session()
                    && let Some(cwd) = STACK::cwd()
                {
                    system_open(cwd);
                }
                if menu_open {
                    GLOBAL::send_action(FsAction::ShowMenu);
                }
            } else if state.picker_ui.results.cursor_disabled() {
                GLOBAL::send_action(FsAction::ShowMenu);
            } else {
                GLOBAL::send_action(FsAction::ShowViews);
            }
        }
        (MouseButton::Left | MouseButton::Right, _) if preview_menu_open => {
            GLOBAL::send_action(FsAction::ShowPreviewMenu);
        }
        _ => {}
    }
}

/// The click resolved most recently and when it landed; kept to tell a double
/// click from two separate ones in the same place.
#[derive(Debug, Clone)]
struct LastClick {
    click: Click,
    at: Instant,
}

/// Whether two clicks count as the same target. The query bar's reported
/// offset shifts when focusing it changes the prompt width, so the offset is
/// ignored there; every other target keeps its exact identity.
fn same_click(
    last: &Click,
    current: &Click,
) -> bool {
    last.button == current.button
        && match (&last.target, &current.target) {
            (ClickTarget::Query { .. }, ClickTarget::Query { .. }) => true,
            (last, current) => last == current,
        }
}

/// Whether this click repeats the previous one within the configured interval.
/// A single click stores itself for the next one to compare against, and a pair
/// is consumed, so a third click starts over.
fn is_double(click: &Click) -> bool {
    let interval = GLOBAL::cfg().mouse.double_click_ms;
    if interval == 0 {
        return false;
    }
    if let Some(last) = STORE::take::<LastClick>()
        && same_click(&last.click, click)
        && last.at.elapsed() < Duration::from_millis(interval)
    {
        return true;
    }
    STORE::set(LastClick {
        click: click.clone(),
        at: Instant::now(),
    });
    false
}

/// Leave a focused prompt for filesystem navigation: in the Nav view go to the
/// parent directory, elsewhere open the focused directory in a Nav view, and in
/// panes without a cwd just leave the prompt.
fn prompt_to_nav(state: &mut MMState<'_>) {
    if !query_prompt::in_prompt() {
        return;
    }
    leave_prompt(state);
    if STACK::nav_cwd().is_some() {
        GLOBAL::send_action(FsAction::Back);
    } else if let Some(cwd) = STACK::cwd() {
        enter_dir_view(state, cwd);
    }
}

/// Toggle the selection of the row under the cursor. The overlay dispatch
/// swallows [`Action::ToggleSelection`](matchmaker::action::Action::ToggleSelection)
/// while the menu is open, so clicks change the selection directly.
fn toggle_selection(state: &mut MMState<'_>) {
    if !policy::effective_caps_current().contains(Capabilities::MULTI_SELECT) {
        return;
    }
    let Some(idx) = state.picker_ui.current_indexed().map(|(idx, _)| idx) else {
        return;
    };
    let selector = state.selector_mut();
    if selector.contains(&idx) {
        selector.shift_remove(&idx);
    } else {
        selector.insert(idx);
    }
    state.picker_ui.results.set_dirty();
}

/// Move the cursor onto the clicked row so the dispatched action applies to it.
/// Right clicks bypass matchmaker's click processing, which only moves the
/// cursor on left clicks.
fn jump_to_row(
    state: &mut MMState<'_>,
    row: u16,
) -> bool {
    if let Some(idx) = state.picker_ui.results.get_index_of_row(row) {
        state.picker_ui.results.cursor_jump(idx);
        true
    } else {
        false
    }
}

/// Leave the prompt, restoring the results cursor and the unlocked config.
fn leave_prompt(state: &mut MMState<'_>) {
    if query_prompt::in_prompt() {
        query_prompt::lock_prompt(state, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(target: ClickTarget) -> Click {
        Click {
            button: MouseButton::Left,
            target,
        }
    }

    #[test]
    fn double_click_ignores_query_offset_shift() {
        assert!(same_click(
            &click(ClickTarget::Query { offset: Some(3) }),
            &click(ClickTarget::Query { offset: Some(1) }),
        ));
        assert!(!same_click(
            &click(ClickTarget::Results { row: 1 }),
            &click(ClickTarget::Results { row: 2 }),
        ));
    }
}
