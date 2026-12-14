//! Mouse click dispatch: a left click on the query bar focuses the cwd (when
//! `focus_cwd_on_click` is set), a left click on a results row leaves that
//! focus and clears the toast, and a right click toggles the clicked row's
//! selection. A second click within
//! [`double_click_interval_ms`](crate::config::InterfaceConfig::double_click_interval_ms)
//! advances into the row, or returns a focused prompt to filesystem
//! navigation, or additionally opens the action menu of the right-clicked row.

use std::time::{Duration, Instant};

use crossterm::event::MouseButton;
use matchmaker::render::{Click, ClickTarget};

use crate::{
    aliases::MMState,
    run::{
        action::{FsAction, launch_program_in_place},
        query_prompt,
        reload::enter_dir_view,
        state::{GLOBAL, STACK, STORE, TOAST},
    },
    ui::OverlayId,
};

/// Dispatch the click resolved by matchmaker, available on the state while the
/// [`Event::Clicked`](matchmaker::message::Event::Clicked) handlers run.
pub fn click_handler(state: &mut MMState<'_>) {
    let Some(click) = state.click().cloned() else {
        return;
    };
    // The menu allows background mouse so its selection can change underneath
    // it; every other overlay owns the input and clicks behind it are inert.
    let menu_open = state.overlay_index() == Some(OverlayId::Menu.index());
    let select =
        click.button == MouseButton::Right && matches!(click.target, ClickTarget::Results { .. });
    if state.overlay_index().is_some() && !(menu_open && select) {
        return;
    }
    if click.button == MouseButton::Right && !GLOBAL::cfg().interface.process_right_clicks {
        return;
    }
    let double = is_double(&click);
    match (click.button, &click.target) {
        (MouseButton::Left, ClickTarget::Results { .. }) => {
            // matchmaker already re-enabled the cursor and jumped it to the
            // row, but the prompt marker would otherwise stay set behind it
            leave_prompt(state);
            if double {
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
            if double {
                prompt_to_nav(state);
            } else if GLOBAL::cfg().interface.focus_cwd_on_click {
                query_prompt::enter_prompt(state);
            }
        }
        // right clicks only apply to an active cursor: jumping the cursor would
        // otherwise leave the prompt's marker set behind an enabled cursor
        (MouseButton::Right, ClickTarget::Results { row })
            if !state.picker_ui.results.cursor_disabled() =>
        {
            jump_to_row(state, *row);
            toggle_selection(state);
            if double {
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
    let picker = &mut state.picker_ui;
    let Some(idx) = picker.current_indexed().map(|(idx, _)| idx) else {
        return;
    };
    if picker.selector.contains(&idx) {
        picker.selector.shift_remove(&idx);
    } else {
        picker.selector.insert(idx);
    }
    picker.results.set_dirty();
}

/// Move the cursor onto the clicked row so the dispatched action applies to it.
/// Right clicks bypass matchmaker's click processing, which only moves the
/// cursor on left clicks.
fn jump_to_row(
    state: &mut MMState<'_>,
    row: u16,
) {
    if let Some(idx) = state.picker_ui.results.get_index_of_row(row) {
        state.picker_ui.results.cursor_jump(idx);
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
