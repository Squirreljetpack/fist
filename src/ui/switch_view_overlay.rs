//! Picker overlay for switching views, plus undo/redo.

use std::borrow::Cow;

use matchmaker::{
    Selector,
    action::Action,
    config::{
        CursorSetting, FrameSetting, OverlayLayoutSettings, PartialFrameSetting, Percentage,
        QueryConfig, ResultsConfig, RowConnectionStyle,
    },
    message::BindDirective,
    nucleo::{ColumnIndexable, ColumnOptions, Injector, Worker},
    render::MMState,
    ui::{
        Constraint, Direction, Frame, Layout, Overlay, OverlayEffect, QueryUI, Rect, ResultsUI,
        SizeHint, utils,
    },
};
use ratatui::widgets::{Borders, Clear, Padding};

use crate::{
    aliases::RenderCtx,
    run::{
        FsView,
        action::FsAction,
        item::PathItem,
        reload::{enter_dir_view, fs_reload},
        state::{GLOBAL, STACK},
    },
    ui::{
        OVERLAY_TICK_RATE, default_query_frame,
        picker_mouse::{PickerMouse, PickerMouseEvent},
    },
    utils::serde::frame_result,
};

const COLUMNS: [&str; 2] = ["name", "description"];
const DESCRIPTION_COLUMN: usize = 1;
const WIDTH_POINTS: &[(u16, Percentage)] = &[(40, Percentage::new(50))];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewKind {
    Nav,
    Parent,
    Find,
    Search,
    Folders,
    Files,
    Programs,
    Mounts,
    Stash(String),
    Undo,
    Redo,
}

#[derive(Clone)]
struct ViewItem {
    kind: ViewKind,
    name: String,
    description: String,
    alias: Option<char>,
}

impl ViewItem {
    fn new(
        kind: ViewKind,
        name: &str,
        description: &str,
        alias: char,
    ) -> Self {
        Self {
            kind,
            name: name.to_string(),
            description: description.to_string(),
            alias: Some(alias),
        }
    }

    /// A configured stash: the row is named after the stash, and the unnamed
    /// default stash is the row named `stash`.
    fn stash(key: &str) -> Self {
        let (name, description) = if key.is_empty() {
            ("stash".to_string(), String::new())
        } else {
            (key.to_string(), "stash".to_string())
        };
        Self {
            kind: ViewKind::Stash(key.to_string()),
            name,
            description,
            alias: None,
        }
    }

    /// Column 1 contents: the description followed by the autoselect alias.
    fn description_text(&self) -> String {
        match self.alias {
            Some(alias) => format!("{} - {alias}", self.description),
            None => self.description.clone(),
        }
    }
}

impl ColumnIndexable for ViewItem {
    fn get_str(
        &self,
        i: usize,
    ) -> Cow<'_, str> {
        match i {
            0 => self.name.as_str().into(),
            1 => self.description_text().into(),
            _ => "".into(),
        }
    }
}

/// The static picker rows: kind, name, description, autoselect alias.
const VIEW_ITEMS: [(ViewKind, &str, &str, char); 10] = [
    (ViewKind::Nav, "nav", "directory listing", 'L'),
    (ViewKind::Parent, "parent", "parent directory", 'P'),
    (ViewKind::Find, "find", "recursive file search", 'F'),
    (ViewKind::Search, "search", "full-text search", 'R'),
    (ViewKind::Folders, "folders", "visited folders", 'D'),
    (ViewKind::Files, "files", "visited files", 'I'),
    (ViewKind::Programs, "programs", "program launcher", 'A'),
    (ViewKind::Mounts, "mounts", "mounts and extractions", 'M'),
    (ViewKind::Undo, "undo", "previous view", 'Z'),
    (ViewKind::Redo, "redo", "next view", 'N'),
];

/// The static rows followed by one entry per configured stash, the unnamed
/// default stash included, omitting the current view.
fn view_items() -> Vec<ViewItem> {
    let has_prev = STACK::has_prev();
    let has_next = STACK::has_next();
    let current = STACK::with_current(|view| match view {
        FsView::Nav { .. } => Some(ViewKind::Nav),
        FsView::Find { .. } => Some(ViewKind::Find),
        FsView::Search { .. } => Some(ViewKind::Search),
        FsView::Folders { .. } => Some(ViewKind::Folders),
        FsView::Files { .. } => Some(ViewKind::Files),
        FsView::Programs { .. } => Some(ViewKind::Programs),
        FsView::Mounts { .. } => Some(ViewKind::Mounts),
        FsView::Stash { stash_name, .. } => Some(ViewKind::Stash(stash_name.clone())),
        FsView::Custom { .. } => None,
    });
    let mut items: Vec<ViewItem> = VIEW_ITEMS
        .iter()
        .filter(|(kind, ..)| match kind {
            ViewKind::Undo => has_prev,
            ViewKind::Redo => has_next,
            _ => true,
        })
        .map(|(kind, name, description, alias)| {
            ViewItem::new(kind.clone(), name, description, *alias)
        })
        .collect();

    let stashes = &GLOBAL::cfg().views.stashes;
    if !stashes.contains_key("") {
        items.push(ViewItem::stash(""));
    }
    let mut names: Vec<&String> = stashes.keys().collect();
    names.sort();
    items.extend(names.into_iter().map(|name| ViewItem::stash(name)));
    items.retain(|item| current.as_ref() != Some(&item.kind));
    items
}

/// Switch to the folders or files history view, reloading in place when that
/// view is already current.
fn open_history(
    state: &mut MMState<'_, PathItem, RenderCtx>,
    folders: bool,
) {
    let current = STACK::with_current(|v| match v {
        FsView::Folders { .. } => folders,
        FsView::Files { .. } => !folders,
        _ => false,
    });
    if current {
        fs_reload(state, false, false);
        return;
    }
    let (content, index) = state.get_content_and_index();
    STACK::save_input(content, index);
    STACK::push(FsView::new_history(folders).set_initial_sort());
    fs_reload(state, true, false);
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SwitchMenuConfig {
    #[serde(with = "frame_result")]
    pub frame: Result<FrameSetting, PartialFrameSetting>,
    /// Query frame.
    pub query_frame: FrameSetting,
    pub results: ResultsConfig,
}

impl Default for SwitchMenuConfig {
    fn default() -> Self {
        Self {
            frame: Err(PartialFrameSetting {
                title: Some("Switch View".into()),
                sides: Some(Borders::ALL),
                padding: Some(Padding::new(2, 2, 0, 1).into()),
                ..Default::default()
            }),
            query_frame: default_query_frame(),
            results: ResultsConfig {
                min_width_from_cols: false,
                ..Default::default()
            },
        }
    }
}

/// Fuzzy picker overlay listing the available view types and stack navigation.
pub struct SwitchViewOverlay {
    config: SwitchMenuConfig,
    query: QueryUI,
    results: ResultsUI,
    worker: Option<Worker<ViewItem, ()>>,
    items: Vec<ViewItem>,
    selector: Selector,
    area: Rect,
    query_dirty: bool,
    mouse: PickerMouse,
}

impl SwitchViewOverlay {
    pub fn new(config: SwitchMenuConfig) -> Self {
        let query = QueryUI::new(QueryConfig {
            prompt: String::new(),
            frame: config.query_frame.clone(),
            ..Default::default()
        });
        let mut results_config = config.results.clone();
        results_config.multi_prefix = String::new();
        results_config.default_prefix = String::new();
        results_config.row_connection = RowConnectionStyle::Full;
        Self {
            config,
            query,
            results: ResultsUI::new(results_config),
            worker: None,
            items: Vec::new(),
            selector: Selector::new(),
            area: Rect::default(),
            query_dirty: true,
            mouse: PickerMouse::default(),
        }
    }

    fn frame(&self) -> &FrameSetting {
        self.config.frame.as_ref().unwrap()
    }

    fn current_item(&self) -> Option<(u32, &ViewItem)> {
        let worker = self.worker.as_ref()?;
        worker.get_nth_indexed(self.results.index())
    }

    fn inner_chunks(
        &self,
        inner: Rect,
    ) -> [Rect; 2] {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(self.query.height()), Constraint::Fill(1)])
            .split(inner);
        [chunks[0], chunks[1]]
    }

    fn dispatch(
        kind: &ViewKind,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) {
        match kind {
            ViewKind::Nav => enter_dir_view(state, STACK::_cwd()),
            ViewKind::Parent => GLOBAL::send_action(FsAction::Back),
            ViewKind::Find => GLOBAL::send_action(FsAction::Find),
            ViewKind::Search => GLOBAL::send_action(FsAction::Search),
            ViewKind::Folders => open_history(state, true),
            ViewKind::Files => open_history(state, false),
            ViewKind::Programs => GLOBAL::send_action(FsAction::Programs),
            ViewKind::Mounts => GLOBAL::send_action(FsAction::Mounts),
            ViewKind::Stash(name) => GLOBAL::send_action(FsAction::OpenStash(name.clone())),
            ViewKind::Undo => GLOBAL::send_action(FsAction::Undo),
            ViewKind::Redo => GLOBAL::send_action(FsAction::Redo),
        }
    }
}

impl Overlay<FsAction, PathItem, RenderCtx> for SwitchViewOverlay {
    fn on_enable(
        &mut self,
        _area: &Rect,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) {
        GLOBAL::send_bind(BindDirective::OverrideTickrate(Some(OVERLAY_TICK_RATE)));
        let items = view_items();
        let mut worker = Worker::new_indexable(COLUMNS, None);
        // a plain query matches the description too, and the description is
        // not required to match at all
        worker.set_column_options(
            DESCRIPTION_COLUMN,
            ColumnOptions::Optional | ColumnOptions::OrUseDefault,
        );
        // equal scores keep the declared row order
        worker.set_stability(1);
        let _ = worker.injector().extend(items.iter().cloned());
        self.results.init(&mut worker);
        self.results.invalidate_widths();
        self.results.cursor_jump(0);
        self.worker = Some(worker);
        self.items = items;
        self.query_dirty = true;
        self.results.set_dirty();
        self.mouse.reset();
    }

    fn on_disable(&mut self) {
        GLOBAL::send_bind(BindDirective::OverrideTickrate(None));
        self.query.clear();
        self.worker = None;
        self.mouse.reset();
    }

    fn handle_mouse(
        &mut self,
        mouse: crossterm::event::MouseEvent,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        let inner = self.frame().inner_of(self.area);
        let [input, results] = self.inner_chunks(inner);
        match self.mouse.handle(
            mouse,
            self.area,
            Some(input),
            results,
            Some(&mut self.query),
            &mut self.results,
        ) {
            PickerMouseEvent::Effect(effect) => effect,
            PickerMouseEvent::Accept => {
                if let Some((_, item)) = self.current_item() {
                    Self::dispatch(&item.kind, state);
                }
                OverlayEffect::Disable
            }
        }
    }

    fn handle_input(
        &mut self,
        c: char,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        // with an empty query, an uppercase alias switches to its view outright
        if self.query.is_empty()
            && c.is_uppercase()
            && let Some(item) = self.items.iter().find(|item| item.alias == Some(c))
        {
            Self::dispatch(&item.kind, state);
            return OverlayEffect::Disable;
        }
        self.query.push_char(c);
        self.query_dirty = true;
        self.results.set_dirty();
        OverlayEffect::None
    }

    fn handle_paste(
        &mut self,
        content: &str,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        self.query.insert_str(content);
        self.query_dirty = true;
        self.results.set_dirty();
        OverlayEffect::None
    }

    fn handle_action(
        &mut self,
        action: &Action<FsAction>,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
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
            Action::Accept => {
                if let Some((_, item)) = self.current_item() {
                    Self::dispatch(&item.kind, state);
                }
                return OverlayEffect::Disable;
            }
            Action::Quit(_) | Action::Custom(FsAction::ShowMenu) => return OverlayEffect::Disable,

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
            Action::ClearQueryRight => self.query.delete_line_end(),
            Action::ClearQueryLeft => self.query.delete_line_start(),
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
                | Action::ClearQueryRight
                | Action::ClearQueryLeft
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
        let max_name = self
            .items
            .iter()
            .map(|item| item.name.len() as u16)
            .max()
            .unwrap_or(0);
        let max_desc = self
            .items
            .iter()
            .map(|item| item.description_text().len() as u16)
            .max()
            .unwrap_or(0);
        let content_width = max_name + max_desc + self.results.config.column_spacing.0;
        let min_width = content_width.saturating_add(self.frame().width());
        let min_height =
            (self.items.len() as u16 + self.query.height()).saturating_add(self.frame().height());

        self.area = utils::default_area(
            [
                SizeHint {
                    adaptive_percentage: WIDTH_POINTS,
                    min: min_width,
                    max: min_width.max(48),
                },
                SizeHint {
                    adaptive_percentage: &[],
                    min: min_height,
                    max: min_height,
                },
            ],
            layout,
            ui_area,
        );

        let inner = self.frame().inner_of(self.area);
        let [input, results] = self.inner_chunks(inner);
        self.query.update_width(input.width);

        let old = (self.results.width(), self.results.height());
        self.results.update_dimensions(results, None);
        if (self.results.width(), self.results.height()) != old {
            self.results.invalidate_widths();
        }
    }

    fn draw(
        &mut self,
        frame: &mut Frame,
    ) {
        let Some(worker) = self.worker.as_mut() else {
            return;
        };

        if self.query_dirty {
            worker.find(&self.query.input());
            self.query_dirty = false;
        }
        let cursor_byte = self.query.byte_index(self.query.cursor() as usize);
        self.results
            .update_active_column(worker.query.active_column_index(cursor_byte));
        self.results
            .update_table(worker, &self.selector, &mut matchmaker::matcher::matcher());

        frame.render_widget(Clear, self.area);
        frame.render_widget(self.frame().as_block(), self.area);

        let inner = self.frame().inner_of(self.area);
        let [input, results] = self.inner_chunks(inner);

        self.query.scroll_to_cursor();
        let p = self.query.cursor_offset(&input);
        if let CursorSetting::Default = self.query.config.cursor {
            frame.set_cursor_position(p);
        }
        frame.render_widget(self.query.make_input(), input);

        self.results.render(frame, results, None);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn aliases_are_unique() {
        let aliases: Vec<char> = VIEW_ITEMS.iter().map(|(_, _, _, alias)| *alias).collect();
        let unique: HashSet<char> = aliases.iter().copied().collect();
        assert_eq!(
            aliases.len(),
            unique.len(),
            "duplicate aliases in {aliases:?}"
        );
    }
}
