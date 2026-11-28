use cba::{_trace, bring::split::split_whitespace_preserve_single_quotes};
use fist_types::{When, filters::SortOrder, git::in_git_repo};
use matchmaker::{config::StringOrInt, message::BindDirective, ui::StatusUI};

use crate::run::state::GLOBAL::db;
use crate::{
    abspath::AbsPath,
    aliases::MMState,
    run::{
        FsPane, query_prompt, selection,
        state::{
            GLOBAL, InPrompt, LockPromptSetting, STACK, STORE, SmartGitVisibility, sort,
            ui::global_ui,
        },
    },
};

pub fn enter_dir_pane(
    state: &mut MMState<'_>,
    path: AbsPath,
) {
    // save input
    let (content, index) = state.get_content_and_index();
    STACK::save_input(content, index);
    // record
    db().bump_path(true, path.clone());

    // apply specific settings
    // cancel the query when leaving a pane that wants it — the input was
    // saved above, so Undo/Back restores it for the dir we're leaving
    if STACK::with_current(FsPane::should_cancel_input_entering_dir) {
        state.picker_ui.query.clear();
    }

    // always clear selections
    state.picker_ui.clear_selections();

    // start pane
    let old = STACK::nav_cwd();
    let is_new = old.is_none();
    // enter_dir_pane is the only fs_reload caller that sets dir_changed = true.
    // is_new && dir_changed is a reserved combination for history pane
    let dir_changed = if is_new {
        false
    } else {
        old.as_ref().is_some_and(|o| o != &path)
    };

    // apply smart git visibility on entering a git repo
    // default_vis is_some is handled separately in fs_reload
    let mut vis = STACK::visibility();
    if is_new && !GLOBAL::cfg().smart_visibility.retain_filetype_filters {
        vis.files = false;
        vis.dirs = false;
    }
    let smart_git_repo = STORE::contains::<SmartGitVisibility>();
    if smart_git_repo && GLOBAL::cfg().panes.nav.default_visibility.is_none() {
        match (
            in_git_repo(old.map(|x| x.inner())),
            in_git_repo(Some(path.inner())),
        ) {
            (false, true) => {
                vis.hidden = true;
                vis.ignore = true;
            }

            (true, false) => {
                vis.hidden = false;
                vis.ignore = false;
            }

            _ => {}
        }
    }

    let pane = FsPane::new_nav(path, vis, Default::default()).set_initial_sort();
    STACK::push(pane);
    fs_reload(state, is_new, dir_changed);
}

pub fn fs_reload(
    state: &mut MMState<'_>,
    is_new: bool,
    // whether the reload re-reads a different directory than
    // the pane currently shows. is_new || dir_changed gates the selection refill and dir-size clear.
    // is_new && dir_changed (Undo/Redo, unmounting into a surviving pane):
    // don't apply default visibility/sort.
    // dir_changed matters for enter_dir, undo/redo, and unmount.
    dir_changed: bool,
) {
    // apply vis/sort changes
    if is_new && !dir_changed {
        STACK::with_current_mut(|pane| {
            let c = GLOBAL::cfg();
            if let Some(pv) = c.panes.default_visibility(pane)
                && let Some(v) = pane.vis_mut()
            {
                v.apply(pv);
            }
        });
    }

    // snapshot hashes of the selected paths
    // before the worker restart wipes the current listing. Refill only if the
    // reload re-reads the same directory.
    {
        let refill =
            GLOBAL::cfg().interface.refill_selections_after_reload && !is_new && !dir_changed;
        if refill && !state.picker_ui.selector.is_empty() {
            let hashes: Vec<u64> = state
                .picker_ui
                .selector
                .iter()
                .filter_map(|&idx| state.picker_ui.worker.get_by_idx(idx))
                .map(|item| selection::hash_path(&item.path))
                .collect();
            STORE::set(selection::PendingSelections(hashes));
        } else {
            STORE::take::<selection::PendingSelections>();
        }
        state.picker_ui.clear_selections();
    }

    sort::set_sort_from_pane(state, false);
    if sort::get_sort().order == SortOrder::size && (is_new || dir_changed) {
        let preserve = GLOBAL::cfg().interface.preserve_size_cache
            && STACK::cwd()
                .as_ref()
                .is_some_and(|p| sort::dir_size().get_path(p.inner()).is_some());
        if !preserve {
            sort::clear_dir_sizes();
        }
    }
    crate::run::state::dir_probe::bump_generation();
    state.worker_restart();
    state.picker_ui.worker.set_data(STACK::render_ctx());

    let injector = state.injector();

    // if !is_new, update state from UI
    // if new, update UI from state: the creator needs ensure the state is correct on creation.
    // (post_reload_new will match UI to state).
    STACK::with_current_mut(|p| match p {
        // (always) inform search pane from query
        FsPane::Search {
            filtering,
            patterns,
            input,
            is_initial,
            ..
        } => {
            if !is_new && !is_initial.take() {
                if *filtering {
                    input.0 = state.picker_ui.query.input(); // input is saved anyway
                } else {
                    *patterns =
                        split_whitespace_preserve_single_quotes(&state.picker_ui.query.input());
                };
            }
        }
        _ => {}
    });

    STACK::populate(injector, || {});

    // --- some post-reload stuff init doesn't need to go through
    // stash the saved index to restore it once synced
    // The index is only saved through FsAction::Undo/Redo/Restart, see [`STACK::save_input`]
    if !state.picker_ui.results.cursor_disabled() {
        if let Some(i) = STACK::take_maybe_index() {
            STORE::set(i);
        }
        state.picker_ui.results.cursor_jump(0);
    } else {
        STACK::take_maybe_index();
    }

    if is_new {
        fs_post_reload_new(state); // called by init
    } else {
        // selections can't be revalidated across a worker restart — clear them
        fs_post_reload(state);
    }

    sync_mode();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActivePaneFilter {
    None,
    Mounts,
    Apps,
}

/// Replace the matchmaker mode stack with the current pane's mode, keeping
/// the `prompt` tag while the query bar is active, and sync the per-pane
/// action filter when entering or leaving filtered panes. Called from
/// [`fs_reload`] and the prompt transitions; startup calls it once for the
/// initial pane.
pub fn sync_mode() {
    thread_local! {
        static LAST_FILTER: std::cell::Cell<ActivePaneFilter> =
            const { std::cell::Cell::new(ActivePaneFilter::None) };
    }

    let (mode, next_filter) = STACK::with_current(|pane| {
        let mode = if STORE::contains::<InPrompt>() {
            format!("{},prompt", pane.mode())
        } else {
            pane.mode().to_string()
        };
        let next_filter = match pane {
            FsPane::Mounts { .. } => ActivePaneFilter::Mounts,
            FsPane::Apps { .. } => ActivePaneFilter::Apps,
            _ => ActivePaneFilter::None,
        };
        (mode, next_filter)
    });
    // the pane stack is thread-local: publish mounts-pane visibility so the
    // discovery task wakes on entry and parks on exit
    crate::mount::discovery::set_pane_active(next_filter == ActivePaneFilter::Mounts);
    if LAST_FILTER.with(|cell| cell.replace(next_filter)) != next_filter {
        let filter = match next_filter {
            ActivePaneFilter::None => None,
            ActivePaneFilter::Mounts => Some(std::sync::Arc::new(
                crate::run::mounts::mounts_pane_action_filter,
            )
                as matchmaker::message::ActionFilter<crate::run::FsAction>),
            ActivePaneFilter::Apps => Some(crate::run::binds::app_pane_action_filter(
                GLOBAL::cfg().interface.allow_nav_in_app,
            )),
        };
        GLOBAL::send_bind(BindDirective::SetActionFilter(filter));
    }
    GLOBAL::send_bind(BindDirective::SetMode(mode));
}

/// Call iff the pane type changes.
///
/// 1. Set pane specific config overrides:
/// - Read the current pane's lock_prompt and default prompt values to appropriately invoke [`lock_prompt`].
/// 2. Reset transient state settings without any configuration knob
/// 3. Set input from pane, clear selections
pub fn fs_post_reload_new(state: &mut MMState<'_>) {
    // apply pane-specific config overrides
    STACK::with_current(|pane| {
        let c = GLOBAL::cfg();
        if let Some(p) = state.preview_ui {
            p.set_layout(c.panes.preview_layout_index(pane));
        };

        if let Some(condition) = c.panes.show_preview(pane) {
            let area = state.ui_size();
            if let Some(p) = state.preview_ui.as_mut() {
                p.config.show = condition;
                p.reevaluate_show_condition(area, true);
            }
        }

        let enter = c.panes.locks_prompt(pane);
        STORE::set(LockPromptSetting(enter));
        // this hides the preview if needed
        match enter {
            When::Always => query_prompt::lock_prompt(state, true),
            When::Never => query_prompt::lock_prompt(state, false),
            When::Auto => {
                let is_nonempty = !state.picker_ui.query.input().is_empty();
                query_prompt::lock_prompt(state, is_nonempty);
            }
        }
    });

    // Reset transient state settings without any configuration knob
    // ----
    // currently only rg supports scroll index
    // lowpri: maybe wider support
    if let Some(p) = state.preview_ui {
        p.config.initial.index = None
    }
    state.picker_ui.results.config.right_align_last = true;

    // Set input from pane, clear selections
    // ----
    // input is nonempty only when called in [`FsAction::Undo`] and [`FsAction::Forward`].

    // if new, update ui from rg state
    // post_reload will set the styling
    state
        .picker_ui
        .query
        .set(STACK::with_current(FsPane::get_input), u16::MAX);
    state.picker_ui.clear_selections();

    fs_post_reload(state);
}

pub fn fs_post_reload(state: &mut MMState<'_>) {
    STACK::with_current(|pane| {
        match pane {
            // we set styles in reload, not on push, because of undo/redo
            FsPane::Search {
                filtering,
                patterns,
                input,
                one_line,
                ..
            } => {
                let f = *filtering;
                if let Some(p) = state.preview_ui {
                    p.config.initial.index = Some(StringOrInt::String("3".to_string()))
                }
                let r = &mut state.picker_ui.results;
                let s = &mut state.picker_ui.status;
                let mm = &global_ui().matchmaker;
                r.config.right_align_last = false;

                if !*one_line {
                    // todo: where to add a place to configure this? pane/ui/other?
                    r.config.separator = mm.horizontal_separator;
                    r.config.stacked_columns = true;
                } else {
                    r.config.separator = Default::default();
                    r.config.stacked_columns = false;
                }

                // set status
                let status = {
                    let c = GLOBAL::cfg();
                    let base = if f {
                        &c.panes.search.fs_status_template
                    } else {
                        &c.panes.search.rg_status_template
                    };
                    let mut t = StatusUI::parse_template_to_status_line(base);
                    let replacement = if f { &patterns.join(" / ") } else { &input.0 };
                    for s in t.spans.iter_mut() {
                        s.content = s.content.replace("{}", replacement).into();
                    }
                    t
                };
                s.set(Some(status));
                s.status_config.show = true;

                state.picker_ui.filtering = f;
            }
            _ => {
                // match pane {
                //     FsPane::Apps { .. } => {
                //     }
                //     _ => {}
                // }

                // restore non-rg settings
                {
                    let r = &mut state.picker_ui.results;
                    r.config.right_align_last = !matches!(pane, FsPane::Mounts { .. });
                    r.config.separator = Default::default();
                    r.config.stacked_columns = false;

                    state.picker_ui.status.set(None);
                }

                state.picker_ui.filtering = true;
            }
        }
        _trace!(pane);
    });
}
