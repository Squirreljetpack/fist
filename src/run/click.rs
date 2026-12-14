//! Mouse click dispatch: a left click on the query bar focuses the cwd (when
//! `focus_cwd_on_click` is set) and reloads an open menu, while a left click
//! on a results row leaves that focus and clears the toast. A second left click
//! within
//! [`double_click_interval_ms`](crate::config::InterfaceConfig::double_click_interval_ms)
//! while the menu is closed advances into the row, or returns a focused prompt
//! to filesystem navigation. When `process_right_clicks` is set, a right click
//! on a results row jumps to the row and opens the context menu, or toggles
//! that row's selection and reloads the menu when the menu is already open.
//! On the query bar a right click toggles the menu. A double right click
//! leaves the prompt and opens the current directory with the system opener,
//! without opening the menu (any menu the first click opened is closed).

use std::time::{Duration, Instant};

use cba::{bait::ResultExt, unwrap};
use crossterm::event::MouseButton;
use matchmaker::render::{Click, ClickTarget};

use crate::run::state::GLOBAL::db;
use crate::{
    aliases::MMState,
    run::{
        action::{FsAction, launch_program_in_place},
        query_prompt,
        reload::enter_dir_view,
        state::{GLOBAL, STACK, STORE, TASKS, TOAST},
    },
    spawn::{Opener, open_wrapped},
    ui::OverlayId,
};

/// Dispatch the click resolved by matchmaker, available on the state while the
/// [`Event::Clicked`](matchmaker::message::Event::Clicked) handlers run.
pub fn click_handler(state: &mut MMState<'_>) {
    let Some(click) = state.click().cloned() else {
        return;
    };
    // Clicks inside the menu's own area are consumed by `MenuOverlay::handle_mouse`,
    // so when `menu_open` is true only clicks outside the menu reach here.
    // Every other overlay consumes all mouse input.
    let menu_open = state.overlay_index() == Some(OverlayId::Menu.index());
    if state.overlay_index().is_some() && !menu_open {
        return;
    }
    if click.button == MouseButton::Right && !GLOBAL::cfg().interface.process_right_clicks {
        return;
    }
    // a click that only passes through an open menu is not an activation: keep
    // it out of the double-click memory so the click after the menu closes
    // still counts as a fresh one. Right clicks on the query bar are the
    // exception: their double opens the cwd and closes the menu.
    let right_query =
        click.button == MouseButton::Right && matches!(click.target, ClickTarget::Query { .. });
    let double = if menu_open && !right_query {
        STORE::take::<LastClick>();
        false
    } else {
        is_double(&click)
    };
    match (click.button, &click.target) {
        (MouseButton::Left, ClickTarget::Results { .. }) => {
            // matchmaker already re-enabled the cursor and jumped it to the
            // row, but the prompt marker would otherwise stay set behind it
            leave_prompt(state);
            if !menu_open && double {
                if STACK::in_programs() && !GLOBAL::cfg().interface.allow_nav_in_programs {
                    launch_program_in_place(state);
                } else {
                    GLOBAL::send_action(FsAction::Advance);
                }
            } else {
                TOAST::clear_sustained();
            }
        }
        // the offset only places the query cursor; focus and unfocus ignore it
        (MouseButton::Left, ClickTarget::Query { .. }) => {
            if !menu_open && double {
                prompt_to_nav(state);
            } else if GLOBAL::cfg().interface.focus_cwd_on_click {
                query_prompt::enter_prompt(state);
            }
        }
        (MouseButton::Right, ClickTarget::Results { row }) => {
            leave_prompt(state);
            let hit = jump_to_row(state, *row);
            if menu_open {
                if hit {
                    toggle_selection(state);
                }
            } else {
                GLOBAL::send_action(FsAction::ShowMenu);
            }
        }
        (MouseButton::Right, ClickTarget::Query { .. }) => {
            if double {
                let in_prompt = query_prompt::in_prompt();
                leave_prompt(state);
                if in_prompt {
                    if let Some(cwd) = STACK::cwd() {
                        let path = cwd.inner().into();
                        TASKS::spawn("open", async move {
                            let conn = unwrap!(db().get_conn(crate::db::DbTable::dirs).await.ok());
                            open_wrapped(Some(conn), Opener::system_detached(), &[path])
                                .await
                                ._elog();
                        });
                    }
                }
                if menu_open {
                    GLOBAL::send_action(FsAction::ShowMenu);
                }
            } else {
                GLOBAL::send_action(FsAction::ShowMenu);
            }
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
    let interval = GLOBAL::cfg().interface.double_click_interval_ms;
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
