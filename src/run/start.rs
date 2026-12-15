use std::{borrow::Cow, ffi::OsString};

use cba::{_trace, bog::BogOkExt, prints};
use fist_types::filters::SortOrder;
use matchmaker::{
    AttachmentFormatter, Either, MatchError, Matchmaker, PickOptions,
    config::{RenderConfig, TerminalConfig, UiConfig},
    event::EventLoop,
    message::Event,
    nucleo::{Color, Column, Span, Text, Worker, injector::WorkerInjector},
    preview::AppendOnly,
};

use fist_types::When;

use crate::run::state::GLOBAL::db;
use crate::{
    aliases::{MMState, RenderCtx},
    cli::CliOpts,
    clipboard,
    config::Config,
    db::{DbTable, Pool},
    display::{display_epoch, human_size},
    errors::CliError,
    mount::{self, MountState},
    run::{
        action::{fsaction_aliaser, fsaction_handler},
        click,
        item::PathItem,
        mm_config::{MATCHER_CONFIG, MMConfig},
        previewer::make_previewer,
        query_prompt,
        register::{MMExt, emit_print, paste_handler, query_handler, sync_handler},
        reload::{fs_post_reload_new, sync_mode},
        state::{
            AcceptAsPrint, DB_FILTER, GLOBAL, HasExplicitOpener, HideMetadata, LockPromptSetting,
            STACK, STORE, SmartGitVisibility, TASKS, TOAST, context::ActionContext, sort,
            ui::global_ui_init,
        },
        view::FsView,
    },
    spawn::{Opener, Program, open_wrapped},
    ui::{
        confirm_overlay::ConfirmOverlay,
        empty_overlay::EmptyOverlay,
        menu_overlay::MenuOverlay,
        options_overlay::OptionsOverlay,
        preview_menu_overlay::PreviewMenuOverlay,
        queue_overlay::{ProgramsOverlay, QueueOverlay},
        switch_view_overlay::SwitchViewOverlay,
    },
    unzip,
    utils::formatter::preview_formatter,
    watcher::FsWatcher,
};

pub type FsInjector = WorkerInjector<PathItem, RenderCtx>;
pub type FsMatchmaker = Matchmaker<PathItem, PathItem, RenderCtx>;

// todo: prompt needs to show initial fs pattern if given
fn make_mm(
    render: RenderConfig,
    tui: TerminalConfig,
    template: Option<String>,
    separator: String,
    print_handle: AppendOnly<String>,
) -> FsMatchmaker {
    // the render cwd is set per populate with `set_data`, before the injector
    // for that populate is created
    let worker = Worker::new_with_data(
        [
            Column::new_indexed("path", |item: &PathItem, d: &RenderCtx, id: Option<u32>| {
                if let Ok([_, o]) = &item.tail
                    && !o.is_empty()
                {
                    return Text::from(o.clone());
                }
                item.render_indexed(id, d.cwd())
            })
            .with_raw(|item: &PathItem, d: &RenderCtx| item.match_name(d.cwd())),
            Column::new("", |item: &PathItem, _| match item.mount_state() {
                Some(state) => format_mount_state(state),
                None => format_tail(item),
            })
            .with_raw(|item: &PathItem, _d: &RenderCtx| {
                // the status glyph is not the row's text: mounts views fuzzy
                // over column 0 (target or custom name) alone
                if item.mount_state().is_some() {
                    Cow::Borrowed("")
                } else {
                    item.tail_raw()
                }
            })
            .highlight_if(|item: &PathItem, _: &RenderCtx| {
                item.mount_state().is_none() && !tail_shows_metadata(item)
            }),
            Column::new("3", |item: &PathItem, _d: &RenderCtx| {
                // rg views only: there the sort is none and metadata holds the packed loc
                if sort::order_is_none()
                    && let Some((line, _)) = item.loc()
                {
                    Text::from(line.to_string())
                } else {
                    Text::from("")
                }
            })
            .without_filtering(),
        ],
        0,
        RenderCtx::default(),
    );
    // the engaged sort is applied by sort::set_sort_from_view
    // (start initializer + fs_reload), not here at worker construction

    // One closure owns the entire accept decision (matchmaker-cli mm.output
    // pattern): the aliaser sets AcceptAsPrint when the keypress resolves to
    // the print flavor; the hook then emits the selection and returns nothing
    // for the opener/programs to consume. Open flavor = selected-or-current
    // clones, consumption unchanged. Runs on the render thread after
    // tui.exit, so STORE/GLOBAL thread-locals are usable.
    let hook_handle = print_handle.clone();
    let hook_template = template.clone();
    let hook_sep = separator.clone();
    let mut mm = Matchmaker::new(worker, move |state: &mut MMState<'_>| {
        if STORE::take::<AcceptAsPrint>().is_some() {
            // the sink consumes a single item (`:d --cd` prints one path)
            let items: Vec<PathItem> = if GLOBAL::cfg().interface.no_multi_print {
                state.current_raw().cloned().into_iter().collect()
            } else {
                state.map_selected_to_vec(|_, it| it.clone())
            };
            for item in &items {
                db().bump_path(item.path.is_dir(), item.path.clone());
                emit_print(&hook_handle, item, hook_template.as_deref(), &hook_sep);
            }
            return vec![];
        }
        state.map_selected_to_vec(|_, it| it.clone())
    });

    mm.config_render(render);
    // command-output copy needs this after `tui` is consumed below
    let _copy_trailing_newline = tui.copy_trailing_newline;
    mm.config_tui(tui);
    mm.config_matcher(MATCHER_CONFIG);

    // registration order = discriminant ownership order on the shared
    // ExecuteSilent/ExecuteAsync interrupts
    mm.register_print_handler(print_handle, template, separator);
    // attach previewer handling alt-h: help display, display file/fn
    mm.register_become_handler();
    mm.register_execute_handler();
    mm.register_execute_silent_handler();
    mm.register_execute_async_handler();
    mm.register_reload_handler();

    mm.register_event_handler(Event::Synced, sync_handler);
    mm.register_event_handler(Event::QueryChange, query_handler);

    // cwd prompt <=> cursor_disabled can change on any cursor movement
    mm.register_event_handler(Event::CursorChange, |state, _| {
        query_prompt::refresh_prompt(state);
    });
    mm.register_event_handler(Event::ResultsScrolled, |_, _| {
        TOAST::clear_sustained();
    });
    mm.register_event_handler(Event::Clicked, |state, _| click::click_handler(state));

    mm
}

/// The mounts view's status cell: a filled dot for live/lost mounts, hollow
/// for one whose destination is gone.
fn format_mount_state(state: MountState) -> Text<'static> {
    let (glyph, color) = match state {
        MountState::Mounted => ("●", Color::Green),
        MountState::Pending => ("●", Color::Cyan),
        MountState::Failed => ("●", Color::Red),
        MountState::Unresponsive => ("●", Color::Yellow),
        MountState::Inactive => ("○", Color::DarkGray),
    };
    Text::from(Span::styled(glyph, color))
}

/// Whether column 2 shows sort metadata instead of the injected tail.
///
/// [`HideMetadata`] keeps the tail visible until an explicit re-sort. Size
/// metadata comes from [`sort::size_of`]: `None` renders blank and `Some(0)`
/// renders `"0 B"`.
fn tail_shows_metadata(item: &PathItem) -> bool {
    let order = sort::get_sort().order;
    matches!(
        order,
        SortOrder::mtime | SortOrder::atime | SortOrder::size
    ) && matches!(&item.tail, Ok([s, _]) if s.is_empty())
        // a fresh sort override hides the metadata override until the
        // first explicit re-sort (ReSort takes the marker)
        && STORE::get::<HideMetadata>().is_none()
}

fn format_tail(item: &PathItem) -> Text<'static> {
    let order = sort::get_sort().order;
    if tail_shows_metadata(item) {
        return match order {
            SortOrder::mtime | SortOrder::atime => {
                let Some(v) = item.value() else {
                    return Text::from("");
                };
                Text::from(display_epoch(v as i64))
            }
            SortOrder::size => match sort::size_of(&item.path) {
                Some(v) => Text::from(human_size(v, true)),
                None => Text::from(""), // not in cache yet (dir pre-fill)
            },
            SortOrder::name | SortOrder::none => unreachable!(),
        };
    }
    item.tail_text()
}

// entrypoint
pub async fn start(
    view: FsView,
    cfg: Config,
    mm_cfg: MMConfig,
    db_pool: Pool,
    cli: CliOpts,
) -> Result<(), CliError> {
    let CliOpts {
        lock_prompt,
        output,
        ui_tier,
        ..
    } = cli;
    crate::run::state::policy::set_base_tier(ui_tier);

    // init configs
    let MMConfig {
        previewer,
        render,
        binds,
        queue,
        programs,
        options,
        prompt,
        menu,
        confirm,
        item_options,
        tui,
        overlay,
        help,
        prompt_locked,
    } = mm_cfg;
    _trace!(cfg);

    STORE::set(render.clone());
    STORE::set(prompt_locked);

    let print_handle = AppendOnly::new();
    let UiConfig {
        tick_rate,
        mouse_events,
        mouse_scroll_debounce_ms,
        ..
    } = render.ui;

    let osc52 = tui.osc52;
    let copy_trailing_newline = tui.copy_trailing_newline;

    // init MM
    let mut mm = make_mm(
        render,
        tui,
        output.format.clone(),
        output.output_sep.clone().unwrap_or_else(|| "\n".into()),
        print_handle.clone(),
    );

    let event_loop = EventLoop::with_binds(binds)
        .with_tick_rate(tick_rate)
        .with_mouse_events(mouse_events)
        .with_scroll_debounce(mouse_scroll_debounce_ms);

    let bind_tx = event_loop.bind_controller();

    // init previewer
    let formatter: AttachmentFormatter<PathItem, RenderCtx> = Either::Right(preview_formatter);
    let binds_ptr = event_loop.get_binds_ptr();
    let preview_menu_binds = binds_ptr.clone();
    let previewer = make_previewer(
        &mut mm,
        previewer,
        formatter,
        Box::new({
            let binds_ptr = binds_ptr.clone();
            move |config| matchmaker::binds::display_help(&binds_ptr.load(), config)
        }),
    );
    let help_binds = binds_ptr.clone();
    mm.register_help_handler(
        Box::new(move |config| matchmaker::binds::display_help(&binds_ptr.load(), config)),
        help,
        help_binds,
    );

    let mut context = ActionContext::new(print_handle.clone());

    // configure mm
    // the empty-state box mirrors the menu's frame
    let empty_overlay = EmptyOverlay::new(
        menu.frame.as_ref().unwrap().clone(),
        menu.min_width,
        "\nNo available\nactions",
    );
    let switch_view_overlay =
        SwitchViewOverlay::new(menu.frame.as_ref().unwrap().clone(), overlay.outer_dim);
    let preview_menu_overlay =
        PreviewMenuOverlay::new(preview_menu_binds, menu.frame.as_ref().unwrap().clone());
    let builder = PickOptions::new()
        .previewer(previewer)
        .event_loop(event_loop)
        .ext_handler(move |x, y| fsaction_handler(x, y, &mut context))
        .ext_aliaser(fsaction_aliaser)
        .initializer(move |state| {
            sort::set_sort_from_view(state, false);
            // the sort fn only governs the next match pass, and populate's
            // first pass already ran before this initializer: re-sort the
            // matches so a view created with an explicit sort starts sorted
            state.worker_resort();
            fs_post_reload_new(state);
            if let Some(enter) = lock_prompt {
                STORE::set(LockPromptSetting(enter));
                match enter {
                    When::Always => query_prompt::lock_prompt(state, true),
                    When::Never => query_prompt::lock_prompt(state, false),
                    When::Auto => {
                        let is_nonempty = !state.picker_ui.query.input().is_empty();
                        query_prompt::lock_prompt(state, is_nonempty);
                    }
                }
            };
            query_prompt::refresh_prompt(state); // defensive
        })
        .paste_handler(paste_handler)
        .overlay_config(overlay)
        .overlay(QueueOverlay::new(queue.clone(), item_options))
        .overlay(ProgramsOverlay::new(programs))
        .overlay(OptionsOverlay::new(options))
        .overlay(ConfirmOverlay::new(confirm));
    let mut builder = builder
        .overlay(MenuOverlay::new(menu, prompt, None))
        .overlay(empty_overlay)
        .overlay(switch_view_overlay)
        .overlay(preview_menu_overlay);

    let render_tx = builder.render_tx();

    // start fs-watcher
    let (watcher, watcher_tx) = FsWatcher::new(cfg.notify, render_tx.clone());

    // init history capabilities
    DB_FILTER
        .set(cfg.history.clone())
        .expect("DB_FILTER initialized more than once");
    GLOBAL::init(cfg.global, render_tx, watcher_tx, db_pool, view, bind_tx);
    let custom_mounts = crate::config::load_mounts_config(crate::cli::paths::mounts_path());
    mount::custom::init(&custom_mounts);
    mount::discovery::set_poll_interval(GLOBAL::cfg().views.mounts.poll_ms);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mount::discovery::set_show_unmounted_volumes(GLOBAL::cfg().views.mounts.show_unmounted_volumes);
    sync_mode();
    if GLOBAL::cfg().smart_visibility.git_repo == When::Always {
        STORE::set(SmartGitVisibility);
    }
    if STACK::with_current(FsView::on_default_sort) {
        STORE::set(HideMetadata);
    }
    if output.opener_parts().0.is_some() {
        STORE::set(HasExplicitOpener);
    }
    sort::set_global_sort_from_view(false);
    clipboard::init(osc52, copy_trailing_newline);
    crate::spawn::init_spawn_with(cfg.misc.spawn_with);
    global_ui_init(cfg.styles);

    // start watcher
    watcher.spawn()._ebog();

    // populate mm
    mm.worker.set_data(STACK::render_ctx());
    STACK::populate(mm.worker.injector(), || {});

    // run and wait for mm
    let ret = mm.pick(builder).await;
    // print before errors
    print_handle.map_to_vec(|s| prints!(s));

    // Stop in-flight transfers under TASKS so any delay is surfaced to the
    // user. The cleanup task waits for them, then ejects this process's
    // mounts and removes the extraction root; both tasks are tracked, so the
    // warn/max deadline (and its logging) covers a detach that bogs down.
    let (transfers_done_tx, transfers_done_rx) = tokio::sync::oneshot::channel::<()>();
    TASKS::spawn_blocking("stopping background transfers", move || {
        crate::run::queue::shutdown(std::time::Duration::from_secs(3));
        let _ = transfers_done_tx.send(());
    });
    TASKS::spawn_blocking(
        "ejecting volumes and cleaning temporary directories",
        move || {
            let _ = transfers_done_rx.blocking_recv();
            unzip::shutdown();
            crate::lessfilter::thumbnail::cleanup_session_tmp();
            mount::shutdown();
        },
    );
    TASKS::shutdown(400, 10, 3000).await;
    // In the programs view, the picked program opens the view's pending files
    // (fs :open, the OpenWith menu action); elsewhere the picked lines are
    // paths to open.
    if let Some(files) = programs_pending_files() {
        match ret {
            Ok(lines) if !lines.is_empty() => {
                launch_program(lines[0].path.clone(), &files).await?;
                Ok(())
            }
            Ok(_) => Ok(()),
            Err(e) => Err(e.into()),
        }
    } else {
        match ret {
            Ok(lines) if lines.is_empty() => Ok(()),
            Ok(lines) => {
                set_envs(&lines);

                let files: Vec<OsString> = lines
                    .iter()
                    .map(|p| OsString::from(p.path.inner()))
                    .collect();
                let conn = db().get_conn(DbTable::programs).await?;
                let (raw, detach) = output.opener_parts();
                let opener = Opener::parse_parts(raw, detach)?;
                if opener.prog.is_some() {
                    crate::spawn::init_spawn_with(Vec::new()); // if opener is set explicitly, ignore spawn_with
                }

                // the default is the same behavior as fs :open, which also called by fs :tool lessfilter open
                open_wrapped(Some(conn), opener, &files).await?;
                Ok(())
            }
            Err(MatchError::Abort(i)) => std::process::exit(i),
            Err(e) => Err(e.into()),
        }
    }
}

/// The active programs view's pending files as `OsString` arguments, or `None` outside an programs view.
pub(crate) fn programs_pending_files() -> Option<Vec<OsString>> {
    STACK::with_current(|p| match p {
        FsView::Programs { pending, .. } => Some(
            pending
                .iter()
                .map(|p| p.inner().as_os_str().to_os_string())
                .collect(),
        ),
        _ => None,
    })
}

/// Launch `prog_path` detached on `files` and record the open in `DbTable::programs`.
pub(crate) async fn launch_program(
    prog_path: crate::abspath::AbsPath,
    files: &[OsString],
) -> Result<(), CliError> {
    let mut conn = db().get_conn(DbTable::programs).await?;
    let cmd = conn.get_cmd(&prog_path).await?;
    let prog = Program::from_scanned_path(prog_path, cmd);
    open_wrapped(Some(conn), Opener::detached(prog), files).await
}

fn set_envs(lines: &[PathItem]) {
    let envs = STACK::with_current(|x| match x {
        FsView::Search { .. } => {
            if lines.len() > 1 {
                return None;
            }
            let (line, col) = lines[0].loc()?;
            Some((line as usize, (col != 0).then_some(col as usize)))
        }
        _ => None,
    });

    if let Some((line, maybe_col)) = envs {
        unsafe {
            std::env::set_var("HIGHLIGHT_LINE", line.to_string());
            if let Some(c) = maybe_col {
                std::env::set_var("HIGHLIGHT_COLUMN", c.to_string());
            }
        }
    }
}
