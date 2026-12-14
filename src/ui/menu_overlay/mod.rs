mod execute;
mod items;

pub(crate) use execute::capture_prompt_target;
pub use execute::rename_prompt_for;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

use crate::aliases::RenderCtx;
use execute::{ActivePrompt, PromptAcceptMode};

use matchmaker::{
    Selector,
    action::Action,
    config::{
        CursorSetting, FrameSetting, OverlayLayoutSettings, PartialFrameSetting, Percentage,
        QueryConfig, ResultsConfig, RowConnectionStyle,
    },
    message::BindDirective,
    nucleo::Worker,
    render::MMState,
    ui::{
        Constraint, Direction, Frame, Layout, Overlay, OverlayEffect, QueryUI, Rect, ResultsUI,
        SizeHint, utils,
    },
};
use ratatui::{
    layout::Position,
    widgets::{Borders, Clear, Padding},
};

use crate::{
    menu::{MenuActions, MenuSnapshot},
    run::{
        action::FsAction,
        item::PathItem,
        state::{GLOBAL, MenuPrompt, PromptKind, STORE, menu_actions},
    },
    ui::{
        OVERLAY_TICK_RATE,
        prompt_overlay::{PromptConfig, PromptOverlay},
    },
    utils::serde::frame_result,
};

use items::{MenuEntry, MenuItem, compute_max_width, stream_menu_items};

/// Column headers of the menu's two-column results table.
const MENU_COLUMNS: [&str; 2] = ["name", "alias"];

/// Width scaling points for the menu: at 40 columns the menu takes 50% of
/// the terminal width, kept constant past the last point.
const MENU_WIDTH_POINTS: &[(u16, Percentage)] = &[(40, Percentage::new(50))];

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MenuConfig {
    #[serde(with = "frame_result")]
    pub frame: Result<FrameSetting, PartialFrameSetting>,
    /// When set, the builtin items get no aliases (custom actions keep their
    /// configured aliases).
    pub no_default_aliases: bool,
    /// When set, removes Move, Copy, Open, and Trash from the menu.
    pub compact: bool,
    /// Minimum menu width.
    pub min_width: u16,
    /// Maximum menu content width (`0` = compute automatically from all
    /// configured menu items at initialization).
    pub max_width: u16,
    /// Minimum menu height.
    pub min_height: u16,
    pub results: ResultsConfig,
}

impl Default for MenuConfig {
    fn default() -> Self {
        let frame = PartialFrameSetting {
            title: Some("Menu".into()),
            sides: Some(Borders::ALL),
            padding: Some(Padding::new(2, 2, 0, 1).into()),
            ..Default::default()
        };
        // column names are wider than the menu content; let the table engine
        // size columns from the item text instead, and hold previous rows on
        // screen while a CursorChange reload streams updated items
        let results = ResultsConfig {
            min_width_from_cols: false,
            delay_clear_ms: 250,
            ..Default::default()
        };
        Self {
            frame: Err(frame),
            no_default_aliases: false,
            compact: false,
            min_width: 16,
            max_width: 0,
            min_height: 12,
            results,
        }
    }
}

/// The menu overlay: a two-column picker of the available actions
/// (name, alias), with a query line, backed by its own nucleo worker.
pub struct MenuOverlay {
    pub config: MenuConfig,
    query: QueryUI,
    results: ResultsUI,
    /// Created on enable and dropped on disable so the matcher state only
    /// lives while the overlay is active.
    worker: Option<Worker<MenuEntry, ()>>,
    area: Rect,
    /// Set whenever the query text changed; drives `worker.find` on the next draw.
    query_dirty: bool,

    /// Prompt state and paths snapshotted when the prompt opens so cursor
    /// movement while typing does not redirect Rename / Extract / New / SetAlias.
    active_prompt: Option<ActivePrompt>,
    pub prompt: PromptOverlay,
    /// The custom actions; only those whose conditions pass are listed.
    /// `None` until the menu first opens, which keeps an invocation that never
    /// shows the menu from parsing the actions files.
    pub actions: Option<Arc<MenuActions>>,

    // required to update table
    selector: Selector,

    /// Set when `ReloadMenu` arrives while a prompt is open so we refresh
    /// once the prompt is cancelled.
    reload_pending: bool,
    /// Visual row and timestamp of the most recent left-click in results, for
    /// double-click execution.
    last_click: Option<(u16, Instant)>,
}

impl MenuOverlay {
    pub fn new(
        config: MenuConfig,
        prompt_config: PromptConfig,
        actions: Option<MenuActions>,
    ) -> Self {
        // The query bar is not configurable: a default QueryUI with no prompt.
        let query = QueryUI::new(QueryConfig {
            prompt: String::new(),
            ..Default::default()
        });
        // The results indentation is always empty and rows always span the
        // full width, silently overriding the user settings.
        let mut results_config = config.results.clone();
        results_config.multi_prefix = String::new();
        results_config.default_prefix = String::new();
        results_config.row_connection = RowConnectionStyle::Full;
        let results = ResultsUI::new(results_config);
        Self {
            config,
            query,
            results,
            worker: None,
            area: Rect::default(),
            query_dirty: true,
            active_prompt: None,
            prompt: PromptOverlay::new(prompt_config),
            actions: actions.map(Arc::new),
            selector: Selector::new(),
            reload_pending: false,
            last_click: None,
        }
    }

    pub fn frame(&self) -> &FrameSetting {
        self.config.frame.as_ref().unwrap()
    }

    fn make_worker() -> Worker<MenuEntry, ()> {
        let mut worker = Worker::new_indexable(MENU_COLUMNS, None);
        worker.nucleo.sort_with(Some(Arc::new(
            |(i, a): (u32, &MenuEntry), (j, b): (u32, &MenuEntry)| match a.rank.cmp(&b.rank) {
                std::cmp::Ordering::Equal => i < j,
                other => other.is_lt(),
            },
        )));
        // coarse stability buckets (like the db views): equal scores keep the
        // item order, so the menu order survives an empty query
        worker.set_stability(5);
        worker
    }

    /// Snapshot the current picker/stack state and stream passing menu items
    /// into the worker on the blocking pool.
    fn start_populate(
        &mut self,
        state: &MMState<'_, PathItem, RenderCtx>,
        restart: bool,
    ) {
        let Some(worker) = self.worker.as_mut() else {
            return;
        };
        self.reload_pending = false;
        if restart {
            worker.restart(true);
            self.results.invalidate_widths();
            self.results.set_dirty();
        }
        let injector = worker.injector();

        let snapshot = MenuSnapshot::capture(state);
        let actions = Arc::clone(self.actions.as_ref().expect("menu actions load on enable"));
        let compact = self.config.compact;
        let no_default_aliases = self.config.no_default_aliases;

        tokio::task::spawn_blocking(move || {
            stream_menu_items(snapshot, actions, compact, no_default_aliases, injector);
        });
    }

    /// Split `inner` into `(input, results)` rows, reserving a 1-row gap.
    fn inner_chunks(
        &self,
        inner: Rect,
    ) -> [Rect; 2] {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(self.query.height()),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .split(inner);
        [chunks[0], chunks[2]]
    }

    /// Guidance for the custom actions currently listed in the menu, in menu
    /// order, with their non-empty `help` field.
    fn action_guidance(&self) -> Vec<(String, String)> {
        let Some(worker) = self.worker.as_ref() else {
            return Vec::new();
        };
        let snapshot = worker.nucleo.snapshot();
        let mut entries: Vec<(usize, String, String)> = (0..snapshot.item_count())
            .filter_map(|i| snapshot.get_item(i))
            .filter_map(|item| {
                let MenuItem::Custom { name, action, .. } = &item.data.item else {
                    return None;
                };
                let help = self.actions.as_deref()?.get(action)?.help.clone();
                (!help.trim().is_empty()).then_some((item.data.rank, name.clone(), help))
            })
            .collect();
        entries.sort_by_key(|(rank, _, _)| *rank);
        entries
            .into_iter()
            .map(|(_, name, help)| (name, help))
            .collect()
    }
}

impl Overlay<FsAction, PathItem, RenderCtx> for MenuOverlay {
    fn on_enable(
        &mut self,
        _area: &Rect,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) {
        // animate the menu: force the ticker to run while it is open
        GLOBAL::send_bind(BindDirective::OverrideTickrate(Some(OVERLAY_TICK_RATE)));

        // the actions load on first open: parsing them, and any warning about
        // a broken file, must not run for invocations that never show the menu
        if self.actions.is_none() {
            self.actions = Some(Arc::clone(menu_actions()));
        }
        if self.config.max_width == 0
            && let Some(actions) = self.actions.as_deref()
        {
            self.config.max_width = compute_max_width(
                actions,
                self.config.compact,
                self.config.no_default_aliases,
                self.config.results.column_spacing.0,
            );
        }

        self.active_prompt = None;
        self.reload_pending = false;
        self.last_click = None;

        if let Some(prompt) = STORE::take::<MenuPrompt>() {
            self.set_prompt(prompt, state);
        }

        let mut worker = Self::make_worker();
        self.results.init(&mut worker);
        self.results.invalidate_widths();
        self.results.cursor_jump(0);
        // Clear any leftover table rows from the previous menu session while
        // `active_injectors() == 0` so `delay_clear_ms` cannot flash stale rows.
        self.results.update_table(
            &mut worker,
            &self.selector,
            &mut matchmaker::matcher::matcher(),
        );
        self.worker = Some(worker);
        self.query_dirty = true;
        self.results.set_dirty();

        self.start_populate(state, false);
    }

    fn on_disable(&mut self) {
        GLOBAL::send_bind(BindDirective::OverrideTickrate(None));
        self.reload_pending = false;
        self.active_prompt = None;
        self.last_click = None;
        self.prompt.on_disable();
        // don't carry the search text into the next open
        self.query.clear();
        // Stops the matcher worker; rebuilt on the next enable.
        self.worker = None;
    }

    fn handle_mouse(
        &mut self,
        mouse: MouseEvent,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        if self.active_prompt.is_some() {
            return OverlayEffect::None;
        }
        let pos = Position::from((mouse.column, mouse.row));
        if !self.area.contains(pos) {
            return OverlayEffect::Passthrough;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.results.cursor_prev();
            }
            MouseEventKind::ScrollDown => {
                self.results.cursor_next();
            }
            MouseEventKind::Down(MouseButton::Right) => {
                return OverlayEffect::Disable;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let inner = self.frame().inner_of(self.area);
                let [input, results] = self.inner_chunks(inner);
                let results_inner = self.results.config.frame.inner_of(results);
                if results_inner.contains(pos) {
                    let row = pos.y - results_inner.top();
                    if let Some(idx) = self.results.get_index_of_row(row) {
                        self.results.cursor_jump(idx);
                        let interval = GLOBAL::cfg().interface.double_click_interval_ms;
                        let double = interval > 0
                            && self.last_click.take().is_some_and(|(last_row, at)| {
                                last_row == row && at.elapsed() < Duration::from_millis(interval)
                            });
                        if double {
                            return self.accept(state, false);
                        }
                        self.last_click = (interval > 0).then(|| (row, Instant::now()));
                    } else {
                        self.last_click = None;
                    }
                } else if input.contains(pos) {
                    self.last_click = None;
                    let text_start_x = input.x + self.query.left();
                    if pos.x >= text_start_x {
                        self.query.set_at_visual_offset(pos.x - text_start_x);
                    } else {
                        self.query.set(None::<String>, 0);
                    }
                } else {
                    self.last_click = None;
                }
            }
            _ => {}
        }
        OverlayEffect::None
    }

    fn handle_input(
        &mut self,
        c: char,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        if let Some(active) = self.active_prompt.clone() {
            if let OverlayEffect::Disable = self.prompt.handle_input(c, state) {
                self.on_prompt_accept(active, PromptAcceptMode::Normal)
            } else {
                OverlayEffect::None
            }
        } else {
            self.query.push_char(c);
            self.query_dirty = true;
            self.results.set_dirty();
            // auto-accept: a query that exactly matches an alias triggers
            // that item
            let input = self.query.input();
            if let Some(worker) = self.worker.as_ref() {
                let snapshot = worker.nucleo.snapshot();
                if let Some(item) = (0..snapshot.item_count())
                    .filter_map(|i| snapshot.get_item(i))
                    .filter(|it| it.data.alias.as_deref() == Some(input.as_str()))
                    .min_by_key(|it| it.data.rank)
                    .map(|it| it.data.item.clone())
                {
                    return self.execute(item, state, false);
                }
            }
            OverlayEffect::None
        }
    }

    fn handle_action(
        &mut self,
        action: &Action<FsAction>,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        if let Action::Custom(FsAction::ReloadMenu) = action {
            if self.active_prompt.is_some() {
                self.reload_pending = true;
            } else {
                self.start_populate(state, true);
            }
            return OverlayEffect::None;
        }

        // help is available even while a prompt is open; opening it closes
        // the menu and requests the pager directly
        if let Action::Custom(FsAction::Help) = action {
            let guidance = self.action_guidance();
            crate::run::register::request_menu_help(guidance, state);
            return OverlayEffect::Disable;
        }

        if let Some(active) = self.active_prompt.clone() {
            // Print("") is the alternative accept for execute (detach) and
            // extract (queue pending instead of starting immediately).
            if matches!(active.kind, PromptKind::Execute | PromptKind::Extract)
                && matches!(action, Action::Print(s) if s.is_empty())
            {
                return self.on_prompt_accept(active, PromptAcceptMode::Print);
            }
            if matches!(active.kind, PromptKind::Execute)
                && matches!(action, Action::Custom(FsAction::ShowPreview))
            {
                return self.on_prompt_accept(active, PromptAcceptMode::Paged);
            }
            // defer to prompt
            match self.prompt.handle_action_(action) {
                None => {}
                Some(false) => {
                    self.active_prompt = None;
                    // a prompt opened from a view keybinding has no menu
                    // behind it the user asked for: close instead
                    if !active.return_menu {
                        return OverlayEffect::Disable;
                    }
                    if std::mem::take(&mut self.reload_pending) {
                        self.start_populate(state, true);
                    }
                }
                Some(true) => return self.on_prompt_accept(active, PromptAcceptMode::Normal),
            }
            return crate::run::action::overlay_fallback(action);
        }

        match action {
            Action::Up(n) => {
                for _ in 0..*n {
                    self.results.cursor_prev();
                }
            }
            Action::Down(n) => {
                for _ in 0..*n {
                    self.results.cursor_next();
                }
            }
            Action::Accept => return self.accept(state, false),
            Action::Print(s) if s.is_empty() => return self.accept(state, true),
            Action::Quit(_) => return OverlayEffect::Disable,
            // the menu toggles closed on its own key; any other bound action
            // is ignored
            Action::Custom(fa) if *fa == FsAction::ShowMenu => return OverlayEffect::Disable,

            // edit actions, mirrored from the main dispatch
            Action::SetQuery(context) => self.query.set(context.clone(), u16::MAX),
            Action::InsertQuery(context) => self.query.insert_str(context),
            Action::ForwardChar => self.query.forward_char(),
            Action::BackwardChar => self.query.backward_char(),
            Action::ForwardWord => self.query.forward_word(),
            Action::BackwardWord => self.query.backward_word(),
            Action::DeleteChar => self.query.delete(),
            Action::DeleteWord => self.query.delete_word(),
            Action::DeleteLineStart => self.query.delete_line_start(),
            Action::DeleteLineEnd => self.query.delete_line_end(),
            Action::ClearQuery => self.query.clear(),
            _ => return crate::run::action::overlay_fallback(action),
        }
        if matches!(
            action,
            Action::SetQuery(_)
                | Action::InsertQuery(_)
                | Action::DeleteChar
                | Action::DeleteWord
                | Action::DeleteLineStart
                | Action::DeleteLineEnd
                | Action::ClearQuery
        ) {
            self.query_dirty = true;
            self.results.set_dirty();
        }
        OverlayEffect::None
    }

    fn area(
        &mut self,
        ui_area: &Rect,
        layout: &OverlayLayoutSettings,
    ) {
        self.prompt.area(ui_area, layout);

        let frame_width = self.frame().width();
        let min_width = self.config.min_width.saturating_add(frame_width);
        let max_width = self
            .config
            .max_width
            .saturating_add(frame_width)
            .max(min_width);
        self.area = utils::default_area(
            [
                SizeHint {
                    adaptive_percentage: MENU_WIDTH_POINTS,
                    min: min_width,
                    max: max_width,
                },
                SizeHint {
                    adaptive_percentage: &[],
                    min: self.config.min_height.saturating_add(self.frame().height()),
                    max: 0,
                },
            ],
            layout,
            ui_area,
        );

        let inner = self.frame().inner_of(self.area);
        let [input, results] = self.inner_chunks(inner);
        self.query.update_width(input.width);

        let old = (self.results.width(), self.results.height());
        self.results.update_dimensions(results);
        if (self.results.width(), self.results.height()) != old {
            self.results.invalidate_widths();
        }
    }

    fn draw(
        &mut self,
        frame: &mut Frame,
    ) {
        if self.active_prompt.is_some() {
            self.prompt.draw(frame);
            return;
        }

        let Some(worker) = self.worker.as_mut() else {
            return;
        };

        // Same update pipeline as the main picker: find -> active column -> table.
        if self.query_dirty {
            worker.find(&self.query.input());
            self.query_dirty = false;
        }
        let cursor_byte = self.query.byte_index(self.query.cursor() as usize);
        self.results
            .update_active_column(worker.query.active_column_index(cursor_byte));
        // menu rows are never selected: a fresh empty selector per draw
        self.results
            .update_table(worker, &self.selector, &mut matchmaker::matcher::matcher());

        frame.render_widget(Clear, self.area);
        frame.render_widget(self.frame().as_block(), self.area);

        let inner = self.frame().inner_of(self.area);
        let [input, results] = self.inner_chunks(inner);

        // Query input
        self.query.update_width(input.width);
        self.query.scroll_to_cursor();
        let p = self.query.cursor_offset(&input);
        if let CursorSetting::Default = self.query.config.cursor {
            frame.set_cursor_position(p);
        }
        frame.render_widget(self.query.make_input(), input);

        // Results
        self.results.render(frame, results);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{abspath::AbsPath, db::Pool, run::FsView, watcher::WatcherMessage};
    use fist_types::filters::{SortOrder, Visibility};
    use matchmaker::{
        config::RenderConfig,
        message::Event,
        nucleo::{Column, Injector},
        render::State,
        ui::{DisplayUI, UI},
    };
    use matchmaker_partial::Apply;
    use ratatui::{Terminal, backend::TestBackend};

    const UI_AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 80,
        height: 24,
    };

    fn init_globals() -> tokio::sync::mpsc::UnboundedReceiver<BindDirective<FsAction>> {
        init_globals_with(crate::config::GlobalConfig::default())
    }

    fn init_globals_with(
        cfg: crate::config::GlobalConfig
    ) -> tokio::sync::mpsc::UnboundedReceiver<BindDirective<FsAction>> {
        let (bind_tx, bind_rx) = tokio::sync::mpsc::unbounded_channel();
        let (render_tx, _render_rx) =
            tokio::sync::mpsc::unbounded_channel::<matchmaker::message::RenderCommand<FsAction>>();
        let (watcher_tx, _watcher_rx) = tokio::sync::mpsc::unbounded_channel::<WatcherMessage>();

        let pool = Pool {
            pool: sqlx::SqlitePool::connect_lazy("sqlite::memory:").unwrap(),
            lambda: None,
            exclude: None,
        };
        let view = FsView::Nav {
            cwd: AbsPath::new("/tmp"),
            sort: SortOrder::default(),
            vis: Visibility::default(),
            input: (String::new(), 0),
            complete: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            depth: 0,
        };

        GLOBAL::init(cfg, render_tx, watcher_tx, pool, view, bind_tx);
        bind_rx
    }

    fn full_config() -> MenuConfig {
        // production applies the partial border onto the overlay border in
        // get_mm_cfg; mirror that so the default renders fully
        let mut config = MenuConfig::default();
        if let Err(partial) = config.frame {
            let mut full = matchmaker::config::OverlayConfig::default().frame;
            full.apply(partial);
            config.frame = Ok(full);
        }
        // tall enough for every builtin item: which items are enabled depends
        // on process-global state (the mount registry among it), and a clipped
        // list would hide the label a test asserts on
        config.min_height = 20;
        config
    }

    fn offline_mm_state() -> (
        matchmaker::ui::UI,
        matchmaker::ui::PickerUI<PathItem, RenderCtx>,
        matchmaker::ui::DisplayUI,
        Option<matchmaker::ui::PreviewUI>,
        matchmaker::render::State,
        tokio::sync::mpsc::UnboundedSender<Event>,
    ) {
        let worker = Worker::new_with_data(
            [Column::new("path", |item: &PathItem, _: &RenderCtx| {
                item.path.to_string_lossy().to_string().into()
            })
            .with_raw(|item: &PathItem, _: &RenderCtx| {
                item.path.to_string_lossy().to_string().into()
            })],
            0,
            RenderCtx::default(),
        );
        let (ui, picker) = UI::new_offline(RenderConfig::default(), worker);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
        (ui, picker, DisplayUI::default(), None, State::new(), tx)
    }

    fn render(overlay: &mut MenuOverlay) -> String {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| overlay.draw(frame)).unwrap();
        let mut text = String::new();
        for y in 0..24 {
            for x in 0..80 {
                text.push_str(terminal.backend().buffer()[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    async fn wait_for_population(overlay: &mut MenuOverlay) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if let Some(worker) = overlay.worker.as_mut() {
                overlay.results.update_table(
                    worker,
                    &overlay.selector,
                    &mut matchmaker::matcher::matcher(),
                );
                // `running` drops between injector pushes; only a worker with
                // no live injector has streamed every item
                if worker.nucleo.active_injectors() == 0 && !overlay.results.status.running {
                    break;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for menu population"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    fn snapshot_labels(overlay: &MenuOverlay) -> Vec<String> {
        let snapshot = overlay.worker.as_ref().unwrap().nucleo.snapshot();
        (0..snapshot.item_count())
            .filter_map(|i| snapshot.get_item(i).map(|it| it.data.label().to_string()))
            .collect()
    }

    #[tokio::test]
    async fn menu_lifecycle() {
        let mut bind_rx = init_globals();
        let mut overlay = MenuOverlay::new(
            full_config(),
            crate::ui::prompt_overlay::PromptConfig::default(),
            Some(crate::menu::MenuActions::default()),
        );
        let (mut ui, mut picker, mut footer, mut preview, mut state, tx) = offline_mm_state();
        // an empty worker has no cursor row; lock the cursor onto the cwd so
        // target-dependent items are listed
        picker.results.disable_cursor(true);
        let mut mm_state = state.dispatcher(&mut ui, &mut picker, &mut footer, &mut preview, &tx);

        {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.on_enable(&UI_AREA, &mut mm_state);
            o.area(
                &UI_AREA,
                &matchmaker::config::OverlayConfig::default().layout,
            );
        }
        assert!(overlay.worker.is_some());
        wait_for_population(&mut overlay).await;

        if let Ok(dir) = bind_rx.try_recv() {
            assert!(matches!(
                dir,
                BindDirective::OverrideTickrate(Some(OVERLAY_TICK_RATE))
            ));
        }

        // the first draw only gathers column widths; subsequent draws render rows
        let _ = render(&mut overlay);
        let _ = render(&mut overlay);

        // a bound FsAction is dropped while the menu is open
        let effect = {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.handle_action(&Action::Custom(FsAction::Move), &mut mm_state)
        };
        assert!(matches!(effect, OverlayEffect::None));

        // typing an alias exactly accepts the matching item, while any other
        // input only filters
        let (alias_effect, filter_effect) = {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            let alias = o.handle_input('M', &mut mm_state);
            let filter = o.handle_input('z', &mut mm_state);
            (alias, filter)
        };
        assert!(matches!(alias_effect, OverlayEffect::Disable));
        assert!(matches!(filter_effect, OverlayEffect::None));
        assert!(
            !overlay.query.input().is_empty(),
            "the filter text survives while the menu is open"
        );

        {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.on_disable();
        }
        assert!(
            overlay.query.input().is_empty(),
            "closing the menu clears the search input"
        );
        assert!(matches!(
            bind_rx.try_recv().unwrap(),
            BindDirective::OverrideTickrate(None)
        ));
        assert!(bind_rx.try_recv().is_err(), "no further bind directives");

        // with default aliases disabled, builtins render no alias column and
        // typing an alias does not accept
        let mut config = full_config();
        config.no_default_aliases = true;
        let mut overlay = MenuOverlay::new(
            config,
            crate::ui::prompt_overlay::PromptConfig::default(),
            Some(crate::menu::MenuActions::default()),
        );
        {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.on_enable(&UI_AREA, &mut mm_state);
            o.area(
                &UI_AREA,
                &matchmaker::config::OverlayConfig::default().layout,
            );
        }
        wait_for_population(&mut overlay).await;
        let _ = render(&mut overlay);
        let effect = {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.handle_input('F', &mut mm_state)
        };
        assert!(matches!(effect, OverlayEffect::None));
    }

    #[tokio::test]
    async fn menu_reloads_on_cursor_change() {
        let _bind_rx = init_globals();
        let actions: crate::menu::MenuActions = toml::from_str(
            r#"
            [txt-only]
            condition = { selected = "cursor", condition = ["ext:txt"] }
            command = "print('txt')"
            prefix = ""
            [zip-only]
            condition = { selected = "cursor", condition = ["ext:zip"] }
            command = "print('zip')"
            prefix = ""
            "#,
        )
        .unwrap();

        let (mut ui, mut picker, mut footer, mut preview, mut state, tx) = offline_mm_state();
        picker.worker.set_stability(5);
        picker.results.update_dimensions(UI_AREA);
        let inj = picker.worker.injector();
        let _ = inj.push(PathItem::new_unchecked(std::path::PathBuf::from(
            "/tmp/alpha.txt",
        )));
        let _ = inj.push(PathItem::new_unchecked(std::path::PathBuf::from(
            "/tmp/beta.zip",
        )));
        drop(inj);
        picker.worker.find("");
        // Let nucleo ingest and match the two items so current_raw() and results status settle.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            picker.results.update_table(
                &mut picker.worker,
                &picker.selector,
                &mut matchmaker::matcher::matcher(),
            );
            if picker.results.status.matched_count == 2 && !picker.results.status.running {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for test picker worker"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(
            picker.current_indexed().unwrap().1.path.as_path(),
            std::path::Path::new("/tmp/alpha.txt")
        );

        let mut overlay = MenuOverlay::new(
            full_config(),
            crate::ui::prompt_overlay::PromptConfig::default(),
            Some(actions),
        );
        {
            let mut mm_state =
                state.dispatcher(&mut ui, &mut picker, &mut footer, &mut preview, &tx);
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.on_enable(&UI_AREA, &mut mm_state);
            o.area(
                &UI_AREA,
                &matchmaker::config::OverlayConfig::default().layout,
            );
        }
        wait_for_population(&mut overlay).await;
        let labels = snapshot_labels(&overlay);
        assert!(
            labels.iter().any(|l| l == "txt-only"),
            "txt-only shown for alpha.txt: {labels:?}"
        );
        assert!(
            !labels.iter().any(|l| l == "zip-only"),
            "zip-only hidden for alpha.txt: {labels:?}"
        );

        // Simulate scrolling the main picker to beta.zip while the menu remains
        // open, then dispatching ReloadMenu as the CursorChange handler does.
        picker.results.cursor_next();
        assert_eq!(
            picker.current_indexed().unwrap().1.path.as_path(),
            std::path::Path::new("/tmp/beta.zip")
        );
        {
            let mut mm_state =
                state.dispatcher(&mut ui, &mut picker, &mut footer, &mut preview, &tx);
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            let effect = o.handle_action(&Action::Custom(FsAction::ReloadMenu), &mut mm_state);
            assert!(matches!(effect, OverlayEffect::None));
        }
        wait_for_population(&mut overlay).await;
        let labels = snapshot_labels(&overlay);
        assert!(
            labels.iter().any(|l| l == "zip-only"),
            "zip-only shown after cursor moves to beta.zip: {labels:?}"
        );
        assert!(
            !labels.iter().any(|l| l == "txt-only"),
            "txt-only removed after cursor moves to beta.zip: {labels:?}"
        );
    }

    #[tokio::test]
    async fn prompt_cancel_follows_return_menu() {
        let _bind_rx = init_globals();
        let (mut ui, mut picker, mut footer, mut preview, mut state, tx) = offline_mm_state();
        let mut mm_state = state.dispatcher(&mut ui, &mut picker, &mut footer, &mut preview, &tx);

        let mut overlay = MenuOverlay::new(
            full_config(),
            crate::ui::prompt_overlay::PromptConfig::default(),
            Some(crate::menu::MenuActions::default()),
        );

        // a prompt opened from a view keybinding only borrows the menu as a
        // host: cancelling closes instead of revealing the menu list
        STORE::set_menu_prompt(Some(MenuPrompt::new(PromptKind::New).return_menu(false)));
        {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.on_enable(&UI_AREA, &mut mm_state);
            o.area(
                &UI_AREA,
                &matchmaker::config::OverlayConfig::default().layout,
            );
        }
        assert!(overlay.active_prompt.is_some(), "the stored prompt opens");
        let effect = {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.handle_action(&Action::Quit(1), &mut mm_state)
        };
        assert!(matches!(effect, OverlayEffect::Disable));

        // a prompt launched by a menu item keeps the menu behind it
        {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.on_enable(&UI_AREA, &mut mm_state);
            o.area(
                &UI_AREA,
                &matchmaker::config::OverlayConfig::default().layout,
            );
        }
        overlay.set_prompt(MenuPrompt::new(PromptKind::New), &mut mm_state);
        let effect = {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.handle_action(&Action::Quit(1), &mut mm_state)
        };
        assert!(matches!(effect, OverlayEffect::None));
        assert!(overlay.active_prompt.is_none(), "cancel closes the prompt");
    }

    #[tokio::test]
    async fn out_of_order_injection_preserves_menu_rank() {
        let _bind_rx = init_globals();
        let actions: crate::menu::MenuActions = toml::from_str(
            r#"
            [alpha]
            command = "print('1')"
            prefix = ""
            help = "help 1"
            [beta]
            command = "print('2')"
            prefix = ""
            help = "help 2"
            [gamma]
            command = "print('3')"
            prefix = ""
            help = "help 3"
            "#,
        )
        .unwrap();

        let mut overlay = MenuOverlay::new(
            full_config(),
            crate::ui::prompt_overlay::PromptConfig::default(),
            Some(actions),
        );
        let mut worker = MenuOverlay::make_worker();
        overlay.results.init(&mut worker);

        let inj = worker.injector();
        for (rank, name) in [(20, "gamma"), (10, "alpha"), (15, "beta")] {
            let _ = inj.push(MenuEntry {
                item: MenuItem::Custom {
                    name: name.to_string(),
                    action: name.to_string(),
                    alias: None,
                },
                alias: None,
                rank,
            });
        }
        drop(inj);

        worker.find("");
        overlay.worker = Some(worker);
        wait_for_population(&mut overlay).await;

        let snapshot = overlay.worker.as_ref().unwrap().nucleo.snapshot();
        let matched: Vec<&str> = snapshot
            .matched_items(..)
            .map(|it| it.data.label())
            .collect();
        assert_eq!(matched, vec!["alpha", "beta", "gamma"]);

        let guidance: Vec<String> = overlay
            .action_guidance()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(guidance, vec!["alpha", "beta", "gamma"]);
    }

    #[tokio::test]
    async fn custom_alias_clobbers_builtin() {
        let _bind_rx = init_globals();
        let actions: crate::menu::MenuActions = toml::from_str(
            r#"
            [view-custom]
            alias = "V"
            command = "print('custom')"
            prefix = ""
            strategy = "ExecSilent"
            close = false
            "#,
        )
        .unwrap();

        let (mut ui, mut picker, mut footer, mut preview, mut state, tx) = offline_mm_state();
        picker.results.disable_cursor(true);
        let mut mm_state = state.dispatcher(&mut ui, &mut picker, &mut footer, &mut preview, &tx);

        let mut overlay = MenuOverlay::new(
            full_config(),
            crate::ui::prompt_overlay::PromptConfig::default(),
            Some(actions),
        );
        {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.on_enable(&UI_AREA, &mut mm_state);
            o.area(
                &UI_AREA,
                &matchmaker::config::OverlayConfig::default().layout,
            );
        }
        wait_for_population(&mut overlay).await;

        let _ = render(&mut overlay);
        let text = render(&mut overlay);
        assert!(
            text.contains("reveal") && !text.contains("reVeal"),
            "builtin Reveal alias is stripped and unbolded:\n{text}"
        );
        assert!(
            text.contains("View-custom"),
            "custom action keeps its alias highlight:\n{text}"
        );

        // Reveal closes the menu (Disable); the custom action has close = false (None).
        let effect = {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.handle_input('V', &mut mm_state)
        };
        assert!(matches!(effect, OverlayEffect::None));
    }

    #[tokio::test]
    async fn menu_handle_mouse() {
        use crossterm::event::KeyModifiers;

        let mut cfg = crate::config::GlobalConfig::default();
        cfg.interface.double_click_interval_ms = 500;
        let _bind_rx = init_globals_with(cfg);

        let (mut ui, mut picker, mut footer, mut preview, mut state, tx) = offline_mm_state();
        picker.results.disable_cursor(true);
        let mut mm_state = state.dispatcher(&mut ui, &mut picker, &mut footer, &mut preview, &tx);

        let mut overlay = MenuOverlay::new(
            full_config(),
            crate::ui::prompt_overlay::PromptConfig::default(),
            Some(crate::menu::MenuActions::default()),
        );
        {
            let o = &mut overlay as &mut dyn Overlay<FsAction, PathItem, RenderCtx>;
            o.on_enable(&UI_AREA, &mut mm_state);
            o.area(
                &UI_AREA,
                &matchmaker::config::OverlayConfig::default().layout,
            );
        }
        wait_for_population(&mut overlay).await;
        let _ = render(&mut overlay);
        let _ = render(&mut overlay);

        let mouse = |kind: MouseEventKind, x: u16, y: u16| MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };

        // Outside menu area passes through.
        let outside = mouse(MouseEventKind::Down(MouseButton::Left), 0, 0);
        assert!(matches!(
            overlay.handle_mouse(outside, &mut mm_state),
            OverlayEffect::Passthrough
        ));

        let inner = overlay.frame().inner_of(overlay.area);
        let [input, results] = overlay.inner_chunks(inner);

        // Scroll inside menu moves menu cursor.
        assert_eq!(overlay.results.index(), 0);
        assert!(matches!(
            overlay.handle_mouse(
                mouse(MouseEventKind::ScrollDown, results.x, results.y),
                &mut mm_state,
            ),
            OverlayEffect::None
        ));
        assert_eq!(overlay.results.index(), 1);
        assert!(matches!(
            overlay.handle_mouse(
                mouse(MouseEventKind::ScrollUp, results.x, results.y),
                &mut mm_state,
            ),
            OverlayEffect::None
        ));
        assert_eq!(overlay.results.index(), 0);

        // Right-click inside menu closes it.
        assert!(matches!(
            overlay.handle_mouse(
                mouse(
                    MouseEventKind::Down(MouseButton::Right),
                    results.x,
                    results.y
                ),
                &mut mm_state,
            ),
            OverlayEffect::Disable
        ));

        // Left-click in query bar positions cursor.
        overlay.query.set("abc".to_string(), 0);
        assert!(matches!(
            overlay.handle_mouse(
                mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    input.x + overlay.query.left() + 2,
                    input.y,
                ),
                &mut mm_state,
            ),
            OverlayEffect::None
        ));
        assert_eq!(overlay.query.cursor(), 2);
        overlay.query.clear();
        overlay.query_dirty = true;
        let _ = render(&mut overlay);

        // Single click on row 0 selects it; double click executes it (row 0 is `new`, opening a prompt).
        assert!(matches!(
            overlay.handle_mouse(
                mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    results.x,
                    results.y
                ),
                &mut mm_state,
            ),
            OverlayEffect::None
        ));
        assert!(overlay.active_prompt.is_none());
        assert!(matches!(
            overlay.handle_mouse(
                mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    results.x,
                    results.y
                ),
                &mut mm_state,
            ),
            OverlayEffect::None
        ));
        assert!(overlay.active_prompt.is_some());

        // Active prompt swallows all mouse events, even outside the menu area.
        assert!(matches!(
            overlay.handle_mouse(outside, &mut mm_state),
            OverlayEffect::None
        ));
        assert!(matches!(
            overlay.handle_mouse(
                mouse(
                    MouseEventKind::Down(MouseButton::Right),
                    results.x,
                    results.y
                ),
                &mut mm_state,
            ),
            OverlayEffect::None
        ));
    }
}
