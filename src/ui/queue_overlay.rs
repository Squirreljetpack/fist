use crate::{
    abspath::AbsPath,
    aliases::RenderCtx,
    cli::paths::__home,
    display::human_size,
    run::{
        FsView,
        action::FsAction,
        item::PathItem,
        queue::{
            QUEUE, QUEUE_STATE, QueueItem, QueueItemState, QueueItemStatus, QueueScope, QueueState,
        },
        state::{GLOBAL, STACK, TOAST, ToastStyle},
    },
    ui::{
        OVERLAY_TICK_RATE,
        components::Gauge,
        input::{InputWidget, InputWidgetConfig},
        item_options_overlay::{ItemOptionsConfig, ItemOptionsEffect, ItemOptionsOverlay},
    },
    utils::serde::frame_result,
};

use cba::bath::PathExt;
use cba::bring::StrExt;
use matchmaker::{
    action::Action,
    config::{FrameSetting, OverlayLayoutSettings, PartialFrameSetting, StyleSetting},
    message::BindDirective,
    render::MMState,
    ui::{Overlay, OverlayEffect, utils},
};
use ratatui::{
    prelude::*,
    widgets::{Cell, Clear, Paragraph, Row, Table, TableState},
};
use unicode_width::UnicodeWidthStr;

use std::{collections::BTreeSet, fmt::Alignment, sync::atomic::Ordering};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QueueConfig {
    #[serde(with = "frame_result")]
    pub frame: Result<FrameSetting, PartialFrameSetting>,
    // pub bar_width: u16,
    pub column_spacing: usize,

    pub cell: StyleSetting,
    pub current_style: StyleSetting,
    pub selected_style: StyleSetting,
    pub editing_style: StyleSetting,
    pub editing_row_style: StyleSetting,
}

impl Default for QueueConfig {
    fn default() -> Self {
        let frame = PartialFrameSetting {
            title: Some("Queue".into()),
            ..Default::default()
        };
        Self {
            frame: Err(frame),
            // bar_width: 15,
            column_spacing: 2,
            cell: Default::default(),
            current_style: StyleSetting {
                bg: Some(Color::Black),
                ..Default::default()
            },
            selected_style: StyleSetting {
                fg: Some(Color::Yellow),
                ..Default::default()
            },
            editing_row_style: Default::default(),
            editing_style: StyleSetting {
                bg: Some(Color::Black),
                ..Default::default()
            },
        }
    }
}

impl QueueConfig {
    /// Row style for a queue table: the current row keeps its own style, with
    /// the selection style patched over it when the row is also selected.
    fn row_style(
        &self,
        is_current: bool,
        is_selected: bool,
        is_editing: bool,
    ) -> Style {
        let base = match (is_current, is_selected) {
            (true, _) => {
                if is_editing {
                    self.editing_row_style
                } else {
                    self.current_style
                }
            }
            (false, true) => self.selected_style,
            (false, false) => self.cell,
        };
        if is_current && is_selected {
            Style::from(base).patch(self.selected_style.into_style_no_submodifiers())
        } else {
            base.into()
        }
    }
}

/// Shared table-selection state for the queue overlays. The shared queue
/// edits source/destination columns `[1, 2]`; the programs view is a single
/// editable path column `[0, 0]` (destination edits are not offered).
pub struct TableSelection {
    pub state: TableState,
    pub selected: BTreeSet<usize>,
    pub editing: Option<(usize, usize, InputWidget)>,
    /// Transient kind filter for the shared queue: `None` shows every kind.
    pub kind_filter: Option<String>,

    pub scope: QueueScope,
    pub path_to_cols: [usize; 2],
    pub available_w: u16,
    pub initial_widths: Vec<u16>,
    pub dirty: bool,
    pub reiinit: bool,
}

impl TableSelection {
    pub fn new(scope: QueueScope) -> Self {
        let path_to_cols = match scope {
            QueueScope::Shared => [1, 2],
            QueueScope::Programs => [0, 0],
        };
        Self {
            state: TableState::new(),
            selected: BTreeSet::new(),
            scope,
            editing: None,
            kind_filter: None,
            path_to_cols,
            available_w: 0,
            initial_widths: vec![],
            dirty: false,
            reiinit: false,
        }
    }

    /// Cycle the shared kind filter with wrapping; changing it clears the
    /// row selections and cancels any row editing.
    pub fn cycle_filter(
        &mut self,
        delta: i32,
    ) {
        let state = QUEUE_STATE.lock().unwrap();
        self.cycle_filter_from(delta, &state);
    }

    /// Cycle the shared kind filter with wrapping against a given [`QueueState`].
    pub fn cycle_filter_from(
        &mut self,
        delta: i32,
        state: &QueueState,
    ) {
        self.kind_filter = state.next_kind(self.kind_filter.as_deref(), delta);
        self.selected.clear();
        self.editing = None;
        self.reiinit = true;
        self.state.select(Some(0));
    }

    pub fn update_editing_widths(
        &mut self,
        widths: &mut [u16],
        area: &mut Rect,
        border_width: u16,
    ) {
        self.dirty = false;
        if let Some((_, col, input)) = &mut self.editing {
            // When editing the destination column, ensure it starts at least at width 6
            if *col == self.path_to_cols[1] && widths[*col] < 6 {
                widths[*col] = 6;
            }

            let val_width = input.inner.input().width() as u16;
            let original_col_w = widths[*col];

            if val_width > original_col_w {
                // Grow as input text exceeds current column width
                let current_total: u16 = widths.iter().sum();

                if original_col_w < 32 && current_total < self.available_w {
                    let diff = (val_width - original_col_w).min(self.available_w - current_total);
                    widths[*col] += diff;
                }
            // responsively shrink to initial width (at least 6 for the destination while editing)
            } else if val_width < original_col_w {
                let initial = if *col == self.path_to_cols[1] {
                    6
                } else {
                    self.initial_widths.get(*col).cloned().unwrap_or(16)
                };
                widths[*col] = val_width.max(initial);
            }

            // Always update input width and recenter area if total width changed
            input.update_width(widths[*col] + 1);
            let new_total_w =
                widths.iter().sum::<u16>() + border_width + widths.len().saturating_sub(1) as u16;
            if area.width != new_total_w {
                utils::update_area(area, Some(new_total_w), None);
                log::trace!("recentered: {area:?} {new_total_w:?} {widths:?}");
            }
        }
    }

    pub fn handle_input(
        &mut self,
        c: char,
    ) -> OverlayEffect {
        if let Some((_, _, input)) = &mut self.editing {
            input.handle_input(c);
            self.dirty = true;
            return OverlayEffect::None;
        }
        OverlayEffect::None
    }

    pub fn handle_paste(
        &mut self,
        content: &str,
    ) -> OverlayEffect {
        if let Some((_, _, input)) = &mut self.editing {
            input.handle_paste(content);
            self.dirty = true;
        }
        OverlayEffect::None
    }

    /// The underlying row index of the current visible selection, if any.
    fn selected_underlying(
        &self,
        visible: &[usize],
        vlen: usize,
    ) -> Option<usize> {
        let i = self.state.selected()?;
        if i >= vlen {
            return None;
        }
        Some(if self.scope == QueueScope::Shared {
            visible[i]
        } else {
            i
        })
    }

    /// Begin editing the source (path) column of `row`. Multi-path rows have
    /// no single source and are left alone.
    fn begin_source_edit(
        &mut self,
        row: usize,
    ) {
        if let Some((src, _)) = QUEUE::scope_get(self.scope, row)
            && let [p] = src.as_slice()
        {
            let mut input = InputWidget::new(InputWidgetConfig::default());
            input.set_value(p.to_string_lossy().into_owned());
            let col = self.path_to_cols[0];
            self.editing = Some((row, col, input));
            self.dirty = true;
        }
    }

    /// Begin editing the destination column of `row`.
    fn begin_dest_edit(
        &mut self,
        row: usize,
    ) {
        if let Some((_, d)) = QUEUE::scope_get(self.scope, row) {
            let mut input = InputWidget::new(InputWidgetConfig::default());
            input.set_value(d.to_string_lossy().into_owned());
            let col = self.path_to_cols[1];
            self.editing = Some((row, col, input));
            self.dirty = true;
        }
    }

    pub fn handle_action(
        &mut self,
        action: &Action<FsAction>,
    ) -> OverlayEffect {
        let len = QUEUE::scope_len(self.scope);
        if len == 0 {
            return OverlayEffect::Disable;
        }

        // the shared queue maps visible (filtered) rows onto underlying
        // shared indices; the programs view has no filter
        let visible = if self.scope == QueueScope::Shared {
            let state = QUEUE_STATE.lock().unwrap();
            state.visible_indices(self.kind_filter.as_deref())
        } else {
            (0..len).collect::<Vec<_>>()
        };
        let vlen = visible.len();

        if let Some((row, col, input)) = &mut self.editing {
            if let Some(accepted) = input.handle_action(action) {
                if accepted {
                    let value = input.value();
                    if *col == self.path_to_cols[0] {
                        let path = AbsPath::new_unchecked(std::path::PathBuf::from(value));
                        if std::fs::symlink_metadata(&path).is_ok() {
                            QUEUE::scope_update(self.scope, *row, Some(path), None);
                            self.editing = None;
                        } else {
                            TOAST::notice(ToastStyle::Error, "Path does not exist");
                        }
                    } else {
                        // destination was updated
                        QUEUE::scope_update(self.scope, *row, None, Some(value.into()));
                        self.editing = None;
                    }
                } else {
                    self.editing = None;
                }
                if self.editing.is_none() {
                    self.reiinit = true;
                }
                return OverlayEffect::None;
            }
            self.dirty = true;
            return OverlayEffect::None;
        }

        // kind filter cycling (shared scope only): Undo/Redo move through the
        // filter values with wrapping
        if self.scope == QueueScope::Shared {
            match action {
                Action::Custom(FsAction::Undo) => {
                    self.cycle_filter(-1);
                    return OverlayEffect::None;
                }
                Action::Custom(FsAction::Redo) => {
                    self.cycle_filter(1);
                    return OverlayEffect::None;
                }
                _ => {}
            }
        }

        match action {
            Action::Up(x) => {
                if vlen > 0
                    && let Some(i) = self.state.selected_mut()
                {
                    *i = i.saturating_sub(*x as usize);
                }
            }
            Action::Down(x) => {
                if vlen > 0
                    && let Some(i) = self.state.selected_mut()
                {
                    *i = (*i + *x as usize).min(vlen.saturating_sub(1));
                }
            }
            Action::Select => {
                if let Some(i) = self.state.selected()
                    && i < vlen
                {
                    self.selected.insert(i);
                }
            }
            Action::Deselect => {
                if let Some(i) = self.state.selected() {
                    self.selected.remove(&i);
                }
            }
            Action::ToggleSelection => {
                if let Some(i) = self.state.selected()
                    && i < vlen
                    && !self.selected.insert(i)
                {
                    self.selected.remove(&i);
                }
            }
            Action::PreviewUp(_) => {
                if let Some(i) = self.state.selected()
                    && i > 0
                {
                    let (under_i, under_j) = if self.scope == QueueScope::Shared {
                        (visible[i], visible[i - 1])
                    } else {
                        (i, i - 1)
                    };
                    QUEUE::scope_swap(self.scope, under_i, under_j);
                    self.state.select(Some(i - 1));
                }
            }
            Action::PreviewDown(_) => {
                if let Some(i) = self.state.selected()
                    && i + 1 < vlen
                {
                    let (under_i, under_j) = if self.scope == QueueScope::Shared {
                        (visible[i], visible[i + 1])
                    } else {
                        (i, i + 1)
                    };
                    QUEUE::scope_swap(self.scope, under_i, under_j);
                    self.state.select(Some(i + 1));
                }
            }
            Action::DeleteChar | Action::Custom(FsAction::Trash(_) | FsAction::Delete(_)) => {
                let mut rows: Vec<usize> = if self.selected.is_empty() {
                    self.state
                        .selected()
                        .filter(|&i| i < vlen)
                        .map(|i| visible[i])
                        .into_iter()
                        .collect()
                } else {
                    self.selected
                        .iter()
                        .filter_map(|&v| visible.get(v).copied())
                        .collect()
                };
                rows.sort_unstable();
                rows.dedup();
                for row in rows.into_iter().rev() {
                    QUEUE::cancel_or_remove(self.scope, row);
                }
                self.selected.clear();
            }
            Action::Accept => {
                if self.scope == QueueScope::Shared {
                    let nav_cwd = STACK::nav_cwd();
                    if !self.selected.is_empty() {
                        let indices: Vec<usize> = self
                            .selected
                            .iter()
                            .filter_map(|&v| visible.get(v).copied())
                            .collect();
                        QUEUE::dispatch(indices, nav_cwd);
                        self.selected.clear();
                    } else if let Some(i) = self.state.selected()
                        && i < vlen
                    {
                        QUEUE::dispatch(vec![visible[i]], nav_cwd);
                    }
                } else {
                    // programs entries are not executable — they are files to open
                    self.selected.clear();
                }
            }
            Action::Custom(FsAction::ShowMenu) if self.scope == QueueScope::Programs => {
                let Some(row) = self.selected_underlying(&visible, vlen) else {
                    return OverlayEffect::None;
                };
                if !QUEUE::scope_row_editable(self.scope, row) {
                    TOAST::push_skipped();
                    return OverlayEffect::None;
                }
                self.begin_source_edit(row);
            }
            Action::Custom(FsAction::Rename) if self.scope == QueueScope::Shared => {
                let Some(row) = self.selected_underlying(&visible, vlen) else {
                    return OverlayEffect::None;
                };
                if !QUEUE::scope_row_editable(self.scope, row) {
                    TOAST::push_skipped();
                    return OverlayEffect::None;
                }
                self.begin_source_edit(row);
            }
            Action::Custom(FsAction::Search) if self.scope == QueueScope::Shared => {
                let Some(row) = self.selected_underlying(&visible, vlen) else {
                    return OverlayEffect::None;
                };
                if !QUEUE::scope_row_editable(self.scope, row) {
                    TOAST::push_skipped();
                    return OverlayEffect::None;
                }
                self.begin_dest_edit(row);
            }
            Action::Custom(FsAction::ShowQueue) => return OverlayEffect::Disable,
            Action::Quit(_) => return OverlayEffect::Disable,
            _ => return crate::run::action::overlay_fallback(action),
        };
        OverlayEffect::None
    }

    pub fn render_editing(
        &mut self,
        frame: &mut matchmaker::ui::Frame<'_>,
        area: Rect,
        widths: &[u16],
        border_left: u16,
        border_top: u16,
        style: Style,
    ) {
        self.render_editing_from(frame, area, widths, border_left, border_top, style, None);
    }

    pub fn render_editing_from(
        &mut self,
        frame: &mut matchmaker::ui::Frame<'_>,
        area: Rect,
        widths: &[u16],
        border_left: u16,
        border_top: u16,
        style: Style,
        queue_state: Option<&QueueState>,
    ) {
        if let Some((row, col, _)) = self.editing {
            let vpos = if self.scope == QueueScope::Shared {
                if let Some(state) = queue_state {
                    state.visible_position_of(self.kind_filter.as_deref(), row)
                } else {
                    let state = QUEUE_STATE.lock().unwrap();
                    state.visible_position_of(self.kind_filter.as_deref(), row)
                }
            } else {
                Some(row)
            };
            let Some(vpos) = vpos else {
                return;
            };
            let offset = self.state.offset();
            if vpos < offset {
                return;
            }
            let row_on_screen = vpos - offset;
            let x_offset = widths[0..col].iter().sum::<u16>() + border_left + col as u16;
            let y_offset = row_on_screen as u16 + border_top + 1;

            let Some((_, _, input)) = &mut self.editing else {
                return;
            };

            // input width is updated in update_widths
            input.scroll_to_cursor();
            let span = input.make_input(style);

            let input_area = Rect {
                x: area.x + x_offset,
                y: area.y + y_offset,
                width: widths[col],
                height: 1,
            };

            frame.render_widget(Paragraph::new(Line::from(span)), input_area);

            let pos = Position::new(input_area.x + input.inner.cursor_rel_offset(), input_area.y);
            frame.set_cursor_position(pos);
        }
    }
}

pub struct QueueOverlay {
    state: TableSelection,
    config: QueueConfig,
    item_options: ItemOptionsOverlay,
    /// Set when closing temporarily to page help, so `on_disable` / `on_enable`
    /// preserve the filter, selection, completed rows, and active item options.
    suspending: bool,
    widths: [u16; 4],
    headers: [String; 4],
    area: Rect,

    extra: (OverlayLayoutSettings, Rect),
}

impl QueueOverlay {
    pub fn new(
        config: QueueConfig,
        item_options: ItemOptionsConfig,
    ) -> Self {
        Self {
            state: TableSelection::new(QueueScope::Shared),
            config,
            item_options: ItemOptionsOverlay::new(item_options),
            suspending: false,
            widths: Default::default(),
            headers: [
                "Kind".pad(1, 0),
                "Source".pad(1, 1),
                "To".pad(1, 1),
                "Progress".pad(0, 1),
            ],
            area: Rect::default(),
            extra: Default::default(),
        }
    }

    pub fn frame(&self) -> &FrameSetting {
        self.config.frame.as_ref().unwrap()
    }

    pub fn width(&self) -> u16 {
        self.area.width.saturating_sub(self.frame().width())
    }

    fn update_widths(
        &mut self,
        items: &[QueueItem],
        available_ui_w: u16,
    ) {
        log::trace!("available: {available_ui_w}");
        if self.state.editing.is_some() {
            log::error!("Unexpected editing");
            return;
        }

        let actions = crate::run::state::menu_actions();
        let mut kind_w = self.headers[0].len() as u16 + 1;
        for item in items {
            kind_w = kind_w.max(actions.short_name(&item.kind).len() as u16 + 1);
        }

        let mut path_w = 16;
        for item in items {
            let width = item.display().width() as u16;
            log::trace!("iw: {width}, {}", item.display());
            path_w = path_w.max(width);
        }

        let mut to_w = self.headers[2].len() as u16;
        for item in items {
            to_w = to_w.max(item.data.to_string_lossy().width() as u16);
        }

        let mut size_w = 10;

        let available_path_w = available_ui_w
            .saturating_sub(kind_w + to_w + size_w)
            .max(16);

        path_w = path_w.min(available_path_w);

        let mut to_w_ = available_ui_w
            .saturating_sub(kind_w + path_w + size_w)
            .max(16)
            .min(to_w);

        self.widths = [kind_w, path_w, to_w_, size_w];
        let mut extra = self
            .widths
            .iter()
            .sum::<u16>()
            .saturating_sub(available_ui_w);

        let mut reduce = |val: &mut u16, min_val: u16| {
            if extra > 0 {
                let can_reduce = val.saturating_sub(min_val);
                let reduction = can_reduce.min(extra);

                *val -= reduction;
                extra -= reduction;
            }
        };

        reduce(&mut path_w, 10);
        reduce(&mut to_w_, to_w.min(6));
        reduce(&mut size_w, 6);
        reduce(&mut kind_w, 5);
        reduce(&mut path_w, 6);
        reduce(&mut size_w, 3);
        reduce(&mut kind_w, 3);
        reduce(&mut to_w, 3);
        reduce(&mut kind_w, 3);

        self.widths = [kind_w, path_w, to_w_, size_w];

        self.state.initial_widths = self.widths.to_vec();
    }

    fn set_area(&mut self) {
        log::trace!("new widths {:?}", self.widths);

        let width = self.widths.iter().sum::<u16>() + self.frame().width() + 3;
        self.area = utils::default_area(
            [width.into(), [self.frame().height() + 4, 0].into()],
            &self.extra.0,
            &self.extra.1,
        );
    }
}

impl Overlay<FsAction, PathItem, RenderCtx> for QueueOverlay {
    fn on_enable(
        &mut self,
        _area: &Rect,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) {
        // keep the queue overlay live: force the ticker to run while it is open
        GLOBAL::send_bind(BindDirective::OverrideTickrate(Some(OVERLAY_TICK_RATE)));
        if std::mem::take(&mut self.suspending) {
            if self.item_options.is_active() {
                self.item_options.reload();
            }
        } else {
            // the kind filter is transient: it always starts at `All`
            self.state.kind_filter = None;
            self.state.selected.clear();
            self.state.state.select(Some(0));
            self.item_options.close();
        }
        QUEUE::check_validity();
    }

    fn on_disable(&mut self) {
        GLOBAL::send_bind(BindDirective::OverrideTickrate(None));
        if !self.suspending {
            self.item_options.close();
            QUEUE::clear_completed_shared(GLOBAL::cfg().queue.clear_completed_on_close);
        }
    }

    fn handle_input(
        &mut self,
        c: char,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        if self.item_options.is_active() {
            return self.item_options.handle_input(c);
        }
        if self.state.editing.is_some() {
            return self.state.handle_input(c);
        }
        match c {
            'q' => OverlayEffect::Disable,
            _ => OverlayEffect::None,
        }
    }

    fn handle_paste(
        &mut self,
        content: &str,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        if self.item_options.is_active() {
            return self.item_options.handle_paste(content);
        }
        self.state.handle_paste(content)
    }

    fn area(
        &mut self,
        ui_area: &Rect,
        layout: &OverlayLayoutSettings,
    ) {
        let state = QUEUE_STATE.lock().unwrap();
        self.state.available_w = ui_area
            .width
            .saturating_sub(self.frame().width())
            .saturating_sub(3); // column spacing
        self.update_widths(&state.shared, self.state.available_w);

        self.extra = (layout.clone(), *ui_area); // lazy method to help recompute area
        self.set_area();
    }

    fn handle_action(
        &mut self,
        action: &Action<FsAction>,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        if self.item_options.is_active() {
            if let ItemOptionsEffect::Help = self.item_options.handle_action(action) {
                self.suspending = true;
                crate::run::register::request_overlay_help(
                    crate::run::register::OverlayHelp::ItemOptions,
                    state,
                );
                return OverlayEffect::Disable;
            }
            return crate::run::action::overlay_fallback(action);
        }
        if let Action::Custom(FsAction::Help) = action {
            self.suspending = true;
            crate::run::register::request_overlay_help(
                crate::run::register::OverlayHelp::Queue,
                state,
            );
            return OverlayEffect::Disable;
        }
        if self.state.editing.is_none()
            && let Action::Custom(FsAction::ShowMenu) = action
        {
            let visible = {
                let state = QUEUE_STATE.lock().unwrap();
                state.visible_indices(self.state.kind_filter.as_deref())
            };
            let Some(row) = self.state.selected_underlying(&visible, visible.len()) else {
                return OverlayEffect::None;
            };
            if !QUEUE::scope_row_editable(QueueScope::Shared, row) {
                TOAST::push_skipped();
                return OverlayEffect::None;
            }
            let Some(kind) = QUEUE::scope_kind(QueueScope::Shared, row) else {
                return OverlayEffect::None;
            };
            if !self.item_options.open(QueueScope::Shared, row) {
                TOAST::notice(ToastStyle::Error, format!("No options for {kind}"));
            }
            return OverlayEffect::None;
        }
        self.state.handle_action(action)
    }

    fn draw(
        &mut self,
        frame: &mut matchmaker::ui::Frame<'_>,
    ) {
        if self.item_options.is_active() {
            self.item_options.draw(frame, self.area);
            return;
        }
        let state = QUEUE_STATE.lock().unwrap();

        if state.shared.is_empty() {
            frame.render_widget(Clear, self.area);
            frame.render_widget(
                Paragraph::new("Queue is empty").block(self.frame().as_block()),
                self.area,
            );
            return;
        }

        if self.state.reiinit {
            self.update_widths(&state.shared, self.state.available_w);
            self.state.dirty = false;
            self.state.reiinit = false;
            log::trace!("new widths {:?}", self.widths);
            self.set_area();
        } else if self.state.dirty {
            let border_w = self.frame().width();
            self.state
                .update_editing_widths(&mut self.widths, &mut self.area, border_w);
        }
        let area = self.area;

        let editing_info = self.state.editing.as_ref().map(|(r, c, _)| (*r, *c));

        // build the table from the visible (filtered) rows; the row
        // positions are visible positions, the cells come from the
        // underlying shared indices
        let visible = state.visible_indices(self.state.kind_filter.as_deref());
        let header =
            Row::new(self.headers.clone()).style(Style::new().add_modifier(Modifier::BOLD));
        let rows: Vec<Row> = visible
            .iter()
            .enumerate()
            .map(|(vpos, &i)| {
                let item = &state.shared[i];
                let is_current = self.state.state.selected() == Some(vpos);
                let is_selected = self.state.selected.contains(&vpos);
                let is_editing = editing_info.is_some_and(|(r, _)| r == i);

                let row_style = self.config.row_style(is_current, is_selected, is_editing);

                let kind = Cell::from(
                    crate::run::state::menu_actions()
                        .short_name(&item.kind)
                        .to_string()
                        .pad(1, 1),
                );
                let path_cell = if is_editing && editing_info.unwrap().1 == 1 {
                    Cell::from("")
                } else {
                    Cell::from(
                        item.display()
                            .ellipsize(self.widths[1] as usize, Alignment::Right),
                    )
                };
                let to_cell = if is_editing && editing_info.unwrap().1 == 2 {
                    Cell::from("")
                } else {
                    Cell::from(item.data.to_string_lossy().into_owned().pad(0, 1))
                };
                let size = Cell::from(item.status.render(
                    self.widths[3] as usize,
                    &self.config,
                    item.src.len(),
                ));

                Row::new(vec![kind, path_cell, to_cell, size]).style(row_style)
            })
            .collect();

        // render table with the transient `[kind: x]` control in the title
        let filter_label = self
            .state
            .kind_filter
            .as_deref()
            .map(|k| crate::run::state::menu_actions().short_name(k))
            .unwrap_or("All");
        let table = Table::new(rows, self.widths)
            .header(header)
            .column_spacing(1)
            .block(
                self.frame()
                    .as_static_block()
                    .title(format!("[kind: {filter_label}]")),
            );
        frame.render_widget(Clear, area);
        frame.render_stateful_widget(table, area, &mut self.state.state);

        self.state.render_editing_from(
            frame,
            area,
            &self.widths,
            self.frame().left(),
            self.frame().top(),
            self.config.editing_style.into(),
            Some(&state),
        );
    }
}

/// The programs view (overlay index 1): single-column list of the paths collected
/// while in the programs view, titled by its config border title (the "Queue"
/// default, like the queue overlay), with a bold "To open:" header.
/// Repurposed from the old 2-column scratch overlay; programs entries have no
/// destination column.
pub struct ProgramsOverlay {
    state: TableSelection,
    config: QueueConfig,
    widths: Vec<u16>,
    area: Rect,

    extra: (OverlayLayoutSettings, Rect),
}

impl ProgramsOverlay {
    pub fn new(config: QueueConfig) -> Self {
        Self {
            state: TableSelection::new(QueueScope::Programs),
            config,
            widths: Vec::new(),
            area: Rect::default(),
            extra: Default::default(),
        }
    }

    pub fn frame(&self) -> &FrameSetting {
        self.config.frame.as_ref().unwrap()
    }

    fn update_widths(
        &mut self,
        items: &[AbsPath],
        available_ui_w: u16,
    ) {
        if self.state.editing.is_some() {
            return;
        }

        let mut path_w = 16u16;
        for p in items {
            path_w = path_w.max(p.display_short(__home()).width() as u16);
        }
        self.widths = vec![path_w.min(available_ui_w.max(16))];
        self.state.initial_widths = self.widths.to_vec();
    }

    fn set_area(&mut self) {
        log::trace!("new widths {:?}", self.widths);

        let width = self.widths.iter().sum::<u16>() + self.frame().width();
        self.area = utils::default_area(
            [width.into(), [self.frame().height() + 4, 0].into()],
            &self.extra.0,
            &self.extra.1,
        );
    }
}

/// The current programs view's pending files, or an empty list outside it.
fn programs_pending() -> Vec<AbsPath> {
    STACK::with_current(|p| match p {
        FsView::Programs { pending, .. } => pending.clone(),
        _ => Vec::new(),
    })
}

impl Overlay<FsAction, PathItem, RenderCtx> for ProgramsOverlay {
    fn on_enable(
        &mut self,
        _area: &Rect,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) {
        self.state.state.select(Some(0));
    }

    fn on_disable(&mut self) {}

    fn handle_input(
        &mut self,
        c: char,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        if self.state.editing.is_some() {
            return self.state.handle_input(c);
        }
        match c {
            'q' => OverlayEffect::Disable,
            _ => OverlayEffect::None,
        }
    }

    fn handle_paste(
        &mut self,
        content: &str,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        self.state.handle_paste(content)
    }

    fn area(
        &mut self,
        ui_area: &Rect,
        layout: &OverlayLayoutSettings,
    ) {
        let pending = programs_pending();
        self.state.available_w = ui_area
            .width
            .saturating_sub(self.frame().width())
            .saturating_sub(self.widths.len().saturating_sub(1) as u16);
        self.update_widths(&pending, self.state.available_w);

        self.extra = (layout.clone(), *ui_area);
        self.set_area();
    }

    fn handle_action(
        &mut self,
        action: &Action<FsAction>,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        self.state.handle_action(action)
    }

    fn draw(
        &mut self,
        frame: &mut matchmaker::ui::Frame<'_>,
    ) {
        let items = programs_pending();

        if self.state.reiinit {
            self.update_widths(&items, self.state.available_w);
            self.set_area();

            self.state.dirty = false;
            self.state.reiinit = false;
        } else if self.state.dirty {
            let border_w = self.frame().width();
            self.state
                .update_editing_widths(&mut self.widths, &mut self.area, border_w);
        }

        let area = self.area;

        if false {
            // Scaffold for a two-column (path + destination) editable table.
            // Preserved so that previous work is not lost.
            let dummy: Vec<(std::path::PathBuf, String)> = vec![
                (
                    std::path::PathBuf::from("~/docs/notes.md"),
                    "~/backup/notes.md".into(),
                ),
                (std::path::PathBuf::from("~/pics/photo.png"), String::new()),
            ];

            let mut path_w = 16u16;
            let mut to_w = 16u16;
            for (p, d) in &dummy {
                path_w = path_w.max(p.display_short(__home()).width() as u16);
                to_w = to_w.max(d.width() as u16);
            }
            let widths = [path_w, to_w];

            let editing_info = self.state.editing.as_ref().map(|(r, c, _)| (*r, *c));
            let rows: Vec<Row> = dummy
                .iter()
                .enumerate()
                .map(|(i, (p, d))| {
                    let is_current = self.state.state.selected() == Some(i);
                    let is_editing = editing_info.is_some_and(|(r, _)| r == i);

                    let row_style = if is_current {
                        if editing_info.is_some() {
                            self.config.editing_row_style
                        } else {
                            self.config.current_style
                        }
                    } else {
                        self.config.cell
                    };
                    let path = if is_editing && editing_info.unwrap().1 == 0 {
                        Cell::from("")
                    } else {
                        Cell::from(p.display_short(__home()))
                    };
                    let to = if is_editing && editing_info.unwrap().1 == 1 {
                        Cell::from("")
                    } else {
                        Cell::from(d.as_str())
                    };
                    Row::new(vec![path, to]).style(row_style)
                })
                .collect();

            let header = Row::new(vec![Cell::from("To open:"), Cell::from("To:")])
                .style(Style::new().add_modifier(Modifier::BOLD));

            let table = Table::new(
                rows,
                widths
                    .iter()
                    .map(|w| Constraint::Length(*w))
                    .collect::<Vec<_>>(),
            )
            .header(header)
            .column_spacing(1)
            .block(self.frame().as_static_block());

            frame.render_widget(Clear, area);
            frame.render_stateful_widget(table, area, &mut self.state.state);
            return;
        }

        let editing_info = self.state.editing.as_ref().map(|(r, c, _)| (*r, *c));

        let rows: Vec<Row> = items
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let is_current = self.state.state.selected() == Some(i);
                let is_selected = self.state.selected.contains(&i);
                let is_editing = editing_info.is_some_and(|(r, _)| r == i);

                let row_style = self.config.row_style(is_current, is_selected, is_editing);

                let path = if is_editing && editing_info.unwrap().1 == 0 {
                    Cell::from("")
                } else {
                    Cell::from(p.display_short(__home()))
                };
                Row::new(vec![path]).style(row_style)
            })
            .collect();

        let header =
            Row::new(vec![Cell::from("To open:")]).style(Style::new().add_modifier(Modifier::BOLD));

        let table = Table::new(
            rows,
            self.widths
                .iter()
                .map(|w| Constraint::Length(*w))
                .collect::<Vec<_>>(),
        )
        .header(header)
        .column_spacing(1)
        .block(self.frame().as_static_block());

        frame.render_widget(Clear, area);
        frame.render_stateful_widget(table, area, &mut self.state.state);

        self.state.render_editing(
            frame,
            area,
            &self.widths,
            self.frame().left(),
            self.frame().top(),
            self.config.editing_style.into(),
        );
    }
}

impl QueueItemStatus {
    pub fn render(
        &self,
        width: usize,
        cfg: &QueueConfig,
        path_count: usize,
    ) -> Line<'static> {
        let size = self.size();
        let progress = self.progress.load(Ordering::Relaxed);
        let state = self.state.load();

        let width = if width == 0 { 10 } else { width };

        let style = match state {
            QueueItemState::Pending => Style::default(),
            QueueItemState::Started => {
                let ratio = progress as f64 / 255.0;
                return Gauge::new().ratio(ratio).render_line(width);
            }
            QueueItemState::CompleteOk => Style::default().fg(Color::Green),
            QueueItemState::PendingErr => Style::default().fg(Color::LightRed),
            QueueItemState::CompleteErr => Style::default().fg(Color::Red),
        };

        // One path has a meaningful input size; a multi-path row's count is
        // already in the path column, and an unknown size (a directory whose
        // total only arrives with the engine's first report) has nothing to
        // show. The dash keeps the state color visible.
        let text = match size {
            Some(size) if path_count <= 1 => human_size(size, true),
            _ => "-".to_string(),
        };
        Line::styled(text.pad_to(width, Alignment::Left), style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_queue_state() -> QueueState {
        let mut state = QueueState::new();
        state.shared = vec![
            QueueItem::new("move".into(), AbsPath::new("/tmp/move_1.txt")),
            QueueItem::new("copy".into(), AbsPath::new("/tmp/copy_1.txt")),
            QueueItem::new("move".into(), AbsPath::new("/tmp/move_2.txt")),
        ];
        state
    }

    #[test]
    fn test_visible_indices_filtering() {
        let state = sample_queue_state();

        // No filter: all rows [0, 1, 2] visible
        assert_eq!(state.visible_indices(None), vec![0, 1, 2]);

        // Filter "copy": only index 1 visible
        assert_eq!(state.visible_indices(Some("copy")), vec![1]);

        // Filter "move": indices 0 and 2 visible
        assert_eq!(state.visible_indices(Some("move")), vec![0, 2]);

        // Filter non-existent kind: empty
        assert_eq!(state.visible_indices(Some("delete")), Vec::<usize>::new());
    }

    #[test]
    fn test_editing_visible_position_mapping() {
        let state = sample_queue_state();

        // When filtered by "copy", underlying row 1 is at visible position 0
        assert_eq!(state.visible_position_of(Some("copy"), 1), Some(0));

        // Underlying row 0 (move) is filtered out
        assert_eq!(state.visible_position_of(Some("copy"), 0), None);
    }

    #[test]
    fn test_cycle_filter_resets_state() {
        let mut table = TableSelection::new(QueueScope::Shared);
        let state = sample_queue_state();
        table.selected.insert(1);
        table.editing = Some((1, 1, InputWidget::new(InputWidgetConfig::default())));
        table.reiinit = false;

        table.cycle_filter_from(1, &state);

        // Cycling filter clears selection, cancels editing, and flags re-initialization
        assert!(table.selected.is_empty());
        assert!(table.editing.is_none());
        assert!(table.reiinit);
        assert_eq!(table.kind_filter, Some("move".to_string()));

        // Cycle next again wraps to "copy"
        table.cycle_filter_from(1, &state);
        assert_eq!(table.kind_filter, Some("copy".to_string()));

        // Cycle next again wraps back to None (All)
        table.cycle_filter_from(1, &state);
        assert_eq!(table.kind_filter, None);
    }
}
