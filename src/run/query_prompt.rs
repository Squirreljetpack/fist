//! The query prompt: its declarative definition, the prompt-mode toggle
//! ([`lock_prompt`]), the cwd-lock entry ([`enter_prompt`]), and the
//! matchmaker-mode sync ([`sync_mode`]).

use cba::_trace;
use matchmaker::config::RenderConfig;
use matchmaker_partial::Apply;
use ratatui::text::Line;

use crate::run::mm_config::PromptLockedConfig;
use crate::run::state::GLOBAL::cfg;
use crate::{
    aliases::MMState,
    run::{
        reload::sync_mode,
        state::{GLOBAL, PromptLocked, STACK, STORE, ui::prompt_main_style},
    },
    utils::formatter::format_prompt,
};

/// Rebuild the query and status configs from the fixed base and the locked
/// overrides. The app view's nested `prompt_locked` layers over the global one.
fn apply_config(state: &mut MMState<'_>) {
    let base = STORE::get::<RenderConfig>().expect("base render config must be stored");
    let mut query = base.query.clone();
    let mut status = base.status.clone();
    if STORE::contains::<PromptLocked>() {
        let mut overrides =
            STORE::get::<PromptLockedConfig>().expect("locked render overrides must be stored");
        if STACK::in_app() {
            let app = &GLOBAL::cfg().views.app.prompt_locked;
            if let Some(q) = &app.query {
                overrides.query = Some(q.clone());
            }
            if let Some(s) = &app.status {
                overrides.status = Some(s.clone());
            }
        }
        if let Some(q) = overrides.query {
            query.apply(q);
        }
        if let Some(s) = overrides.status {
            status.apply(s);
        }
    }
    state.picker_ui.query.config = query;
    state.picker_ui.status.status_config = status;
    state.picker_ui.status.init();
    state.picker_ui.status.set(None);
}

/// Declarative prompt:
/// - cursor disabled (prompt mode): the directory prompt (falls back to the
///   configured default prompt when there is no cwd);
/// - otherwise: "d: " / "f: " when visibility is dirs-only / files-only,
///   else the view's configured prompt.
pub fn refresh_prompt(state: &mut MMState<'_>) {
    if state.picker_ui.results.cursor_disabled() {
        if let Some(cwd) = STACK::cwd() {
            let content = format_prompt(&GLOBAL::cfg().interface.cwd_prompt.clone(), &cwd);
            state
                .picker_ui
                .query
                .set_prompt_line(Line::styled(content, prompt_main_style()));
        } else {
            state.picker_ui.query.set_prompt(None);
        };
    } else {
        let vis = STACK::with_current(|p| p.vis());
        if let Some(vis) = vis
            && vis.dirs
            && !vis.files
        {
            state
                .picker_ui
                .query
                .set_prompt_line(Line::styled("d: ", prompt_main_style()));
        } else if let Some(vis) = vis
            && vis.files
            && !vis.dirs
        {
            state
                .picker_ui
                .query
                .set_prompt_line(Line::styled("f: ", prompt_main_style()));
        } else {
            // the view's configured prompt applied via temporary setters;
            // views without a configured prompt restore the config default
            let (custom_prompt, custom_style) = STACK::with_current(|view| {
                (
                    cfg().views.prompt(view),
                    cfg()
                        .views
                        .prompt_style(view)
                        .map(ratatui::style::Style::from),
                )
            });

            match (custom_prompt, custom_style) {
                (None, None) => state.picker_ui.query.set_prompt(None),
                (p, s) => {
                    let prompt = p.unwrap_or_else(|| state.picker_ui.query.config.prompt.clone());
                    let style =
                        s.unwrap_or_else(|| state.picker_ui.query.config.prompt_style.into());

                    state
                        .picker_ui
                        .query
                        .set_prompt_line(Line::styled(prompt, style));
                }
            }
        }
    }
}

/// Toggle the prompt mode (raw flag): the query bar is active while in the
/// prompt — edit-actions (left/right, Delete, paste) edit the query instead
/// of navigating, the border marks the mode, and `enter = false` also
/// restores the cursor if it was disabled. The cwd lock implies the prompt
/// mode and additionally makes actions apply to the cwd.
pub fn lock_prompt(
    state: &mut MMState<'_>,
    enter: bool,
) {
    _trace!(enter);
    // the marker tracks the raw prompt state (query bar active)
    let was_in_prompt = STORE::contains::<PromptLocked>();
    if enter {
        STORE::set(PromptLocked);
    } else {
        STORE::take::<PromptLocked>();
    }
    // mirror only on real transitions so the mode stack stays balanced
    if was_in_prompt != enter {
        sync_mode();
    }
    apply_config(state);
    if !enter {
        state.stash_preview_visibility(None);
        // leaving the prompt restores the cursor (the caller may still move
        // it afterwards)
        if state.picker_ui.results.cursor_disabled() {
            state.picker_ui.results.disable_cursor(false);
        }
    }
    refresh_prompt(state);
}

/// Whether the query bar is active (the raw prompt state).
pub fn in_prompt() -> bool {
    STORE::contains::<PromptLocked>()
}

/// Prompt entry for a "cursor-disabling pathway" (Up/Down past the ends,
/// first Accept, JumpOrAccept(0)): enters the prompt and locks the active item
/// onto the cwd — actions then apply to the cwd. Returns `false` (and does
/// nothing) when there is no cwd to point at — Apps views — in which case
/// the caller passes the triggering key through. Unlike [`lock_prompt`]
/// this entry also disables the results cursor: the prompt shows the cwd,
/// the selection is the locked item.
pub fn enter_prompt(state: &mut MMState<'_>) -> bool {
    if STACK::cwd().is_none() {
        return false;
    }
    if !state.picker_ui.results.cursor_disabled()
        && GLOBAL::cfg().interface.hide_preview_when_cursor_disabled
        && let Some(_p) = state.preview_ui
    {
        state.stash_preview_visibility(Some(false));
    }
    // enter the prompt mode unconditionally
    let was_in_prompt = STORE::contains::<PromptLocked>();
    STORE::set(PromptLocked);
    if !was_in_prompt {
        sync_mode();
    }
    apply_config(state);
    state.picker_ui.results.disable_cursor(true);
    refresh_prompt(state);
    true
}
