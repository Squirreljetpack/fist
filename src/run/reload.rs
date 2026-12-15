use cba::{_trace, bring::split::split_whitespace_preserve_single_quotes};
use fist_types::{When, filters::SortOrder, git::in_git_repo};
use matchmaker::{config::StringOrInt, message::BindDirective, ui::StatusUI};

use crate::run::state::GLOBAL::db;
use crate::{
    abspath::AbsPath,
    aliases::MMState,
    run::{
        FsView,
        item::short_display,
        query_prompt, selection,
        state::{
            GLOBAL, LockPromptSetting, PromptLocked, STACK, STORE, SmartGitVisibility, TOAST,
            ToastStyle, sort, ui::global_ui,
        },
    },
};

pub fn enter_dir_view(
    state: &mut MMState<'_>,
    path: AbsPath,
) {
    // save input
    let (content, index) = state.get_content_and_index();
    STACK::save_input(content, index);
    // record
    db().bump_path(true, path.clone());

    // apply specific settings
    // cancel the query when leaving a view that wants it — the input was
    // saved above, so Undo/Back restores it for the dir we're leaving
    if STACK::with_current(FsView::should_cancel_input_entering_dir) {
        state.picker_ui.query.clear();
    }

    // always clear selections
    state.clear_selections();

    // start view
    let old = STACK::nav_cwd();
    let is_new = old.is_none();
    // enter_dir_view is the only fs_reload caller that sets dir_changed = true.
    // is_new && dir_changed is a reserved combination for history view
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
    if smart_git_repo && GLOBAL::cfg().views.nav.default_visibility.is_none() {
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

    let view = FsView::new_nav(path, vis, Default::default()).set_initial_sort();
    STACK::push(view);
    fs_reload(state, is_new, dir_changed);
}

pub fn fs_reload(
    state: &mut MMState<'_>,
    is_new: bool,
    // whether the reload re-reads a different directory than
    // the view currently shows. is_new || dir_changed gates the selection refill and dir-size clear.
    // is_new && dir_changed (Undo/Redo, unmounting into a surviving view):
    // don't apply default visibility/sort.
    // dir_changed matters for enter_dir, undo/redo, and unmount.
    dir_changed: bool,
) {
    // apply vis/sort changes
    if is_new && !dir_changed {
        STACK::with_current_mut(|view| {
            let c = GLOBAL::cfg();
            if let Some(pv) = c.views.default_visibility(view)
                && let Some(v) = view.vis_mut()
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
        if refill && !state.selections().is_empty() {
            let hashes: Vec<u64> = state
                .selections()
                .iter()
                .filter_map(|&idx| state.picker_ui.worker.get_by_idx(idx))
                .map(|item| selection::hash_path(&item.path))
                .collect();
            STORE::set(selection::PendingSelections(hashes));
        } else {
            STORE::take::<selection::PendingSelections>();
        }
        state.clear_selections();
    }

    sort::set_sort_from_view(state, false);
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
        // (always) inform search view from query
        FsView::Search {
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
enum ActiveViewFilter {
    None,
    Mounts,
    Programs,
}

/// Replace the matchmaker mode stack with the current view's mode, keeping
/// the `prompt` tag while the query bar is active, and sync the per-view
/// action filter when entering or leaving filtered views. Called from
/// [`fs_reload`] and the prompt transitions; startup calls it once for the
/// initial view.
pub fn sync_mode() {
    thread_local! {
        static LAST_FILTER: std::cell::Cell<ActiveViewFilter> =
            const { std::cell::Cell::new(ActiveViewFilter::None) };
    }

    let (mode, next_filter) = STACK::with_current(|view| {
        let mode = if STORE::contains::<PromptLocked>() {
            format!("{},prompt", view.mode())
        } else {
            view.mode().to_string()
        };
        let next_filter = match view {
            FsView::Mounts { .. } => ActiveViewFilter::Mounts,
            FsView::Programs { .. } => ActiveViewFilter::Programs,
            _ => ActiveViewFilter::None,
        };
        (mode, next_filter)
    });
    // the view stack is thread-local: publish mounts-view visibility so the
    // discovery task wakes on entry and parks on exit
    crate::mount::discovery::set_view_active(next_filter == ActiveViewFilter::Mounts);
    if LAST_FILTER.with(|cell| cell.replace(next_filter)) != next_filter {
        let filter = match next_filter {
            ActiveViewFilter::None => None,
            ActiveViewFilter::Mounts => Some(std::sync::Arc::new(
                crate::run::mounts::mounts_view_action_filter,
            )
                as matchmaker::message::ActionFilter<crate::run::FsAction>),
            ActiveViewFilter::Programs => Some(crate::run::binds::programs_view_action_filter(
                GLOBAL::cfg().interface.allow_nav_in_programs,
            )),
        };
        GLOBAL::send_bind(BindDirective::SetActionFilter(filter));
    }
    GLOBAL::send_bind(BindDirective::SetMode(mode));
}

/// Switch to the programs view for `files`, with the same bookkeeping as
/// `FsAction::Programs`/the menu "Open with" action: save input, enter the view,
/// reload, then toast the pending targets.
///
/// The toast is pushed *after* `fs_reload` because entering a view clears the
/// toasts of the one left (`STACK::push`/`set_or_push` -> `TOAST::clear()`).
/// `files` is stored on the view even when empty (so accepting a program is a
/// no-op rather than acting on a stale queue), but an empty set produces no
/// toast — there is nothing being opened.
pub fn enter_programs_view(
    state: &mut MMState<'_>,
    files: Vec<AbsPath>,
) {
    if STACK::in_programs() {
        return;
    }

    let displays: Vec<_> = files.iter().map(|p| short_display(p, None)).collect();

    let (content, index) = state.get_content_and_index();
    STACK::save_input(content, index);

    let view = FsView::new_programs(files);
    if STACK::set_or_push(view) {
        fs_reload(state, true, false);
    } else {
        fs_reload(state, false, false);
    }

    if !displays.is_empty() {
        TOAST::push(ToastStyle::Normal, "Opening", displays);
    }
}

/// Call iff the view type changes.
///
/// 1. Set view specific config overrides:
/// - Read the current view's lock_prompt and default prompt values to appropriately invoke [`lock_prompt`].
/// 2. Reset transient state settings without any configuration knob
/// 3. Set input from view, clear selections
pub fn fs_post_reload_new(state: &mut MMState<'_>) {
    // apply view-specific config overrides
    STACK::with_current(|view| {
        let c = GLOBAL::cfg();
        if let Some(p) = state.preview_ui {
            p.set_layout(c.views.preview_layout_index(view));
        };

        if let Some(condition) = c.views.show_preview(view) {
            let area = state.ui_size();
            if let Some(p) = state.preview_ui.as_mut() {
                p.config.show = condition;
                p.reevaluate_show_condition(area, true);
            }
        }

        let enter = c.views.locks_prompt(view);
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

    // Set input from view, clear selections
    // ----
    // input is nonempty only when called in [`FsAction::Undo`] and [`FsAction::Forward`].

    // if new, update ui from rg state
    // post_reload will set the styling
    state
        .picker_ui
        .query
        .set(STACK::with_current(FsView::get_input), u16::MAX);
    state.clear_selections();

    fs_post_reload(state);
}

pub fn fs_post_reload(state: &mut MMState<'_>) {
    STACK::with_current(|view| {
        match view {
            // we set styles in reload, not on push, because of undo/redo
            FsView::Search {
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
                    // todo: where to add a place to configure this? view/ui/other?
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
                        &c.views.search.fs_status_template
                    } else {
                        &c.views.search.rg_status_template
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
                // match view {
                //     FsView::Programs { .. } => {
                //     }
                //     _ => {}
                // }

                // restore non-rg settings
                {
                    let r = &mut state.picker_ui.results;
                    r.config.right_align_last = !matches!(view, FsView::Mounts { .. });
                    r.config.separator = Default::default();
                    r.config.stacked_columns = false;

                    state.picker_ui.status.set(None);
                }

                state.picker_ui.filtering = true;
            }
        }
        _trace!(view);
    });
}
