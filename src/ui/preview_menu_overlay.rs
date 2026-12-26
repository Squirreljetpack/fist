//! Context-menu picker for preview modes and lessfilter actions.
//!
//! The menu discovers the actions currently bound in the active resolved bind
//! map, so it automatically follows capability/UI-tier filtering and user
//! keybinding overrides. Preview modes stay open after activation so the user
//! can try several modes; lessfilter actions close the menu before running.

use std::borrow::Cow;
use std::sync::Arc;

use arc_swap::ArcSwap;
use crossterm::event::MouseEvent;
use matchmaker::{
    Selector,
    action::Action,
    binds::ResolvedBindMap,
    config::{
        CursorSetting, FrameSetting, OverlayLayoutSettings, PartialFrameSetting, QueryConfig,
        ResultsConfig, RowConnectionStyle,
    },
    message::BindDirective,
    nucleo::{ColumnIndexable, ColumnOptions, Injector, Worker},
    render::MMState,
    ui::{
        Constraint, Direction, Frame, Layout, Overlay, OverlayEffect, QueryUI, Rect, ResultsUI,
        SizeHint, utils,
    },
};
use ratatui::{
    prelude::*,
    widgets::{Borders, Clear, Padding, Paragraph},
};

use crate::{
    aliases::RenderCtx,
    lessfilter::Preset,
    run::{
        action::{FsAction, overlay_fallback},
        item::PathItem,
        state::GLOBAL,
    },
    ui::{
        OVERLAY_TICK_RATE, default_query_frame,
        picker_mouse::{PickerMouse, PickerMouseEvent},
    },
    utils::serde::frame_result,
};
use fist_types::When;

const COLUMNS: [&str; 2] = ["action", "keys"];
const WIDTH_POINTS: &[(u16, matchmaker::config::Percentage)] =
    &[(40, matchmaker::config::Percentage::new(50))];
const MIN_WIDTH: u16 = 32;
const MAX_WIDTH: u16 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewMenuKind {
    /// Checkbox-style preview mode; activating keeps the menu open.
    PreviewMode,
    /// Lessfilter action; activating closes the menu.
    Lessfilter,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreviewMenuItem {
    pub(crate) action: Action<FsAction>,
    pub(crate) kind: PreviewMenuKind,
    pub(crate) label: String,
    pub(crate) keys: Vec<String>,
    pub(crate) checked: bool,
}

impl PreviewMenuItem {
    fn prefix(&self) -> &'static str {
        match self.kind {
            PreviewMenuKind::PreviewMode if matches!(self.action, Action::NextPreview) => "",
            PreviewMenuKind::PreviewMode => {
                if self.checked {
                    "[x] "
                } else {
                    "[ ] "
                }
            }
            PreviewMenuKind::Lessfilter => "",
        }
    }
}

impl ColumnIndexable for PreviewMenuItem {
    fn get_str(
        &self,
        i: usize,
    ) -> Cow<'_, str> {
        match i {
            0 => Cow::Owned(format!("{}{}", self.prefix(), self.label)),
            1 => Cow::Owned(self.keys.join(", ")),
            _ => Cow::Borrowed(""),
        }
    }
}

fn when_label(when: When) -> &'static str {
    match when {
        When::Never => "never",
        When::Auto => "auto",
        When::Always => "always",
    }
}

fn preview_mode_label(
    preset: Preset,
    when: When,
) -> String {
    let mut label = format!("show: {preset}");
    if when != When::Auto {
        label.push_str(&format!(" (header: {})", when_label(when)));
    }
    label
}

fn lessfilter_label(
    preset: Preset,
    paging: bool,
    header: When,
) -> String {
    let mut label = format!("run: {preset}");
    if paging {
        label.push_str(" (paged)");
    }
    if header != When::Auto {
        label.push_str(&format!(" (header: {})", when_label(header)));
    }
    label
}

fn preview_payload_label(payload: &str) -> String {
    let payload = payload.trim();
    let first = payload.lines().next().unwrap_or(payload);
    let short: String = first.chars().take(40).collect();
    let short = if first.chars().count() > 40 {
        format!("{short}...")
    } else {
        short
    };
    if short.is_empty() {
        "show".to_string()
    } else {
        format!("show: {short}")
    }
}

fn item_kind(action: &Action<FsAction>) -> Option<PreviewMenuKind> {
    match action {
        Action::Custom(FsAction::LessfilterPreview(..))
        | Action::Preview(_)
        | Action::SetPreview(_)
        | Action::NextPreview
        | Action::TogglePreviewWrap => Some(PreviewMenuKind::PreviewMode),
        Action::Custom(FsAction::ShowPreview) | Action::Custom(FsAction::Lessfilter { .. }) => {
            Some(PreviewMenuKind::Lessfilter)
        }
        // Explicitly excluded preview navigation/scroll/resize and all other
        // actions.
        _ => None,
    }
}

fn item_label(action: &Action<FsAction>) -> String {
    match action {
        Action::Custom(FsAction::LessfilterPreview(preset, when)) => {
            preview_mode_label(*preset, *when)
        }
        Action::Custom(FsAction::ShowPreview) => "run: show".to_string(),
        Action::Custom(FsAction::Lessfilter {
            preset,
            paging,
            header,
            ..
        }) => lessfilter_label(*preset, *paging, *header),
        Action::Preview(payload) => preview_payload_label(payload),
        Action::SetPreview(Some(idx)) => format!("layout: {}", *idx as usize),
        Action::SetPreview(None) => "layout: default".to_string(),
        Action::NextPreview => "layout: next".to_string(),
        Action::TogglePreviewWrap => "wrap".to_string(),
        _ => String::new(),
    }
}

/// Collect the live preview and lessfilter actions from `binds`.
///
/// Identical actions bound to multiple keys are merged and keep all key hints.
/// Preview modes come first, followed by lessfilter actions.
pub(crate) fn build_items(binds: &ResolvedBindMap<FsAction>) -> Vec<PreviewMenuItem> {
    let mut items: Vec<PreviewMenuItem> = Vec::new();
    for (trigger, actions) in binds.iter() {
        let key = trigger.to_string();
        for action in actions.iter() {
            let Some(kind) = item_kind(action) else {
                continue;
            };
            if let Some(existing) = items.iter_mut().find(|item| item.action == *action) {
                existing.keys.push(key.clone());
            } else {
                items.push(PreviewMenuItem {
                    action: action.clone(),
                    kind,
                    label: item_label(action),
                    keys: vec![key.clone()],
                    checked: false,
                });
            }
        }
    }
    for item in &mut items {
        item.keys.sort();
        item.keys.dedup();
    }
    items.sort_by(|a, b| {
        let section = |kind: PreviewMenuKind| match kind {
            PreviewMenuKind::PreviewMode => 0u8,
            PreviewMenuKind::Lessfilter => 1u8,
        };
        section(a.kind)
            .cmp(&section(b.kind))
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| a.action.to_string().cmp(&b.action.to_string()))
    });
    if let Some(pos) = items
        .iter()
        .position(|item| item.action == Action::NextPreview)
    {
        let item = items.remove(pos);
        items.push(item);
    } else {
        items.push(PreviewMenuItem {
            action: Action::NextPreview,
            kind: PreviewMenuKind::PreviewMode,
            label: item_label(&Action::NextPreview),
            keys: Vec::new(),
            checked: false,
        });
    }
    items
}

fn refresh_checked(
    items: &mut [PreviewMenuItem],
    state: &MMState<'_, PathItem, RenderCtx>,
) -> bool {
    let default_preview = Preset::Preview.to_command_string(When::Auto, true);
    let mut changed = false;
    for item in items {
        let checked = match &item.action {
            Action::Custom(FsAction::LessfilterPreview(preset, when)) => {
                let target = preset.to_command_string(*when, true);
                state.preview_visible() && state.preview_payload() == &target
            }
            Action::Preview(payload) => {
                state.preview_visible() && state.preview_payload() == payload
            }
            Action::SetPreview(Some(idx)) => state
                .preview_ui
                .as_ref()
                .is_some_and(|ui| ui.layout_idx() == *idx as usize),
            Action::SetPreview(None) => state.preview_ui.as_ref().is_some_and(|ui| {
                state.preview_visible()
                    && state.preview_payload() == ui.command()
                    && state.preview_payload() != &default_preview
            }),
            Action::TogglePreviewWrap => state.preview_ui.as_ref().is_some_and(|ui| ui.is_wrap()),
            _ => false,
        };
        if item.checked != checked {
            item.checked = checked;
            changed = true;
        }
    }
    changed
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PreviewMenuConfig {
    #[serde(with = "frame_result")]
    pub frame: Result<FrameSetting, PartialFrameSetting>,
    /// Query frame.
    pub query_frame: FrameSetting,
    pub results: ResultsConfig,
}

impl Default for PreviewMenuConfig {
    fn default() -> Self {
        Self {
            frame: Err(PartialFrameSetting {
                title: Some("Preview".into()),
                sides: Some(Borders::ALL),
                padding: Some(Padding::new(2, 2, 0, 1).into()),
                ..Default::default()
            }),
            query_frame: default_query_frame(),
            results: ResultsConfig {
                min_width_from_cols: false,
                right_align_last: true,
                ..Default::default()
            },
        }
    }
}

/// Picker overlay listing the currently bound preview modes and lessfilter
/// actions.
pub struct PreviewMenuOverlay {
    binds_ptr: Arc<ArcSwap<ResolvedBindMap<FsAction>>>,
    loaded_binds: Option<Arc<ResolvedBindMap<FsAction>>>,
    config: PreviewMenuConfig,
    query: QueryUI,
    results: ResultsUI,
    worker: Option<Worker<PreviewMenuItem, ()>>,
    selector: Selector,
    items: Vec<PreviewMenuItem>,
    area: Rect,
    query_dirty: bool,
    mouse: PickerMouse,
}

impl PreviewMenuOverlay {
    pub fn new(
        binds_ptr: Arc<ArcSwap<ResolvedBindMap<FsAction>>>,
        config: PreviewMenuConfig,
    ) -> Self {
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
            binds_ptr,
            loaded_binds: None,
            config,
            query,
            results: ResultsUI::new(results_config),
            worker: None,
            selector: Selector::new(),
            items: Vec::new(),
            area: Rect::default(),
            query_dirty: true,
            mouse: PickerMouse::default(),
        }
    }

    fn frame(&self) -> &FrameSetting {
        self.config.frame.as_ref().unwrap()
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

    fn make_worker() -> Worker<PreviewMenuItem, ()> {
        let mut worker = Worker::new_indexable(COLUMNS, None);
        worker.set_column_options(1, ColumnOptions::Optional | ColumnOptions::OrUseDefault);
        worker.set_stability(1);
        worker
    }

    fn rebuild_worker(
        &mut self,
        preserve_cursor: bool,
    ) {
        let cursor = if preserve_cursor {
            self.results.index()
        } else {
            0
        };
        let first_init = self.worker.is_none();
        let mut worker = Self::make_worker();
        let _ = worker.injector().extend(self.items.iter().cloned());
        if first_init {
            self.results.init(&mut worker);
        }
        self.results.invalidate_widths();
        self.results.cursor_jump(cursor);
        self.worker = Some(worker);
        self.query_dirty = true;
        self.results.set_dirty();
    }

    fn reload_items(
        &mut self,
        state: &MMState<'_, PathItem, RenderCtx>,
        preserve_cursor: bool,
    ) -> bool {
        let binds = self.binds_ptr.load_full();
        let binds_changed = self
            .loaded_binds
            .as_ref()
            .is_none_or(|loaded| !Arc::ptr_eq(loaded, &binds));
        let mut changed = binds_changed;
        if binds_changed {
            self.items = build_items(&binds);
            self.loaded_binds = Some(binds);
        }
        changed |= refresh_checked(&mut self.items, state);
        if changed {
            self.rebuild_worker(preserve_cursor);
        }
        changed
    }

    fn activate_current(&mut self) -> OverlayEffect {
        let Some((_, item)) = self
            .worker
            .as_ref()
            .and_then(|worker| worker.get_nth_indexed(self.results.index()))
        else {
            return OverlayEffect::Disable;
        };
        let action = item.action.clone();
        let kind = item.kind;
        GLOBAL::send_action(action);
        match kind {
            PreviewMenuKind::PreviewMode => OverlayEffect::None,
            PreviewMenuKind::Lessfilter => OverlayEffect::Disable,
        }
    }
}

impl Overlay<FsAction, PathItem, RenderCtx> for PreviewMenuOverlay {
    fn on_enable(
        &mut self,
        _area: &Rect,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) {
        GLOBAL::send_bind(BindDirective::OverrideTickrate(Some(OVERLAY_TICK_RATE)));
        self.query.clear();
        self.loaded_binds = None;
        self.reload_items(state, false);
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
        mouse: MouseEvent,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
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
            PickerMouseEvent::Accept => self.activate_current(),
        }
    }

    fn handle_input(
        &mut self,
        c: char,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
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
        _state: &mut MMState<'_, PathItem, RenderCtx>,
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
            Action::Accept => return self.activate_current(),
            Action::Quit(_) | Action::Custom(FsAction::ShowPreviewMenu) => {
                return OverlayEffect::Disable;
            }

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
            _ => return overlay_fallback(action),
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
        let label_width = self
            .items
            .iter()
            .map(|item| item.prefix().len() as u16 + item.label.chars().count() as u16)
            .max()
            .unwrap_or(0);
        let keys_width = self
            .items
            .iter()
            .map(|item| item.keys.join(", ").chars().count() as u16)
            .max()
            .unwrap_or(0);
        let spacing = self.results.config.column_spacing.0;
        let content_width = label_width + keys_width + spacing;
        let min_width = content_width
            .saturating_add(self.frame().width())
            .max(MIN_WIDTH);
        let max_width = (min_width + 24).min(MAX_WIDTH.max(min_width));
        let rows = self.items.len().max(1) as u16;
        let min_height = (rows + self.query.height()).saturating_add(self.frame().height());
        self.area = utils::default_area(
            [
                SizeHint {
                    adaptive_percentage: WIDTH_POINTS,
                    min: min_width,
                    max: max_width,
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
        frame.render_widget(Clear, self.area);
        frame.render_widget(self.frame().as_block(), self.area);
        let inner = self.frame().inner_of(self.area);
        let [input, results] = self.inner_chunks(inner);

        let p = self.query.cursor_offset(&input);
        if let CursorSetting::Default = self.query.config.cursor {
            frame.set_cursor_position(p);
        }
        frame.render_widget(self.query.make_input(), input);

        if self.items.is_empty() {
            frame.render_widget(
                Paragraph::new("No preview actions")
                    .alignment(Alignment::Center)
                    .wrap(ratatui::widgets::Wrap { trim: true }),
                results,
            );
            return;
        }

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
        self.results.render(frame, results, None);
    }

    fn post_render(
        &mut self,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) {
        self.reload_items(state, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{
        binds::default_binds,
        policy::{UiTier, ViewFilterKind, build_action_filter},
    };
    use matchmaker::{
        action::Actions,
        binds::{BindMap, BindMapExt, bindmap, key},
    };

    fn bind_info_and_display() -> ResolvedBindMap<FsAction> {
        let binds = bindmap!(
            key!('a'), key!('b') => Action::Custom(FsAction::LessfilterPreview(Preset::Info, When::Auto)),
            key!('c') => Action::Custom(FsAction::LessfilterPreview(Preset::Display, When::Auto)),
        );
        binds.resolve_semantics(&[])
    }

    fn apply_filter(
        binds: &BindMap<FsAction>,
        tier: UiTier,
    ) -> ResolvedBindMap<FsAction> {
        let filter = build_action_filter(tier.caps(), ViewFilterKind::Normal);
        let mut filtered = binds.clone();
        if let Some(filter) = filter {
            filtered.retain(|_, actions| {
                let mut out = Vec::new();
                for action in std::mem::take(&mut actions.0) {
                    match filter(&action) {
                        None => out.push(action),
                        Some(replacement) => out.extend(replacement.0),
                    }
                }
                actions.0 = out;
                !actions.0.is_empty()
            });
        }
        filtered.resolve_semantics(&[])
    }

    #[test]
    fn deduplicates_multi_bound_actions_and_preserves_keys() {
        let items = build_items(&bind_info_and_display());
        assert_eq!(items.len(), 3);
        assert_eq!(items.last().unwrap().action, Action::NextPreview);

        let info = items
            .iter()
            .find(|item| {
                item.action == Action::Custom(FsAction::LessfilterPreview(Preset::Info, When::Auto))
            })
            .expect("info preview item");
        assert_eq!(info.keys, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn reflects_filtered_ui_tiers() {
        let mut binds = default_binds();
        binds.insert(
            key!('p').into(),
            Actions::from(Action::Custom(FsAction::LessfilterPreview(
                Preset::Info,
                When::Auto,
            ))),
        );
        binds.insert(
            key!('o').into(),
            Actions::from(Action::Custom(FsAction::new_lessfilter(
                Preset::Edit,
                false,
            ))),
        );
        binds.insert(
            key!('s').into(),
            Actions::from(Action::Custom(FsAction::ShowPreview)),
        );

        let restricted = build_items(&apply_filter(&binds, UiTier::Restricted));
        assert!(
            !restricted
                .iter()
                .any(|item| matches!(item.action, Action::Custom(FsAction::Lessfilter { .. })))
        );

        for tier in [UiTier::Basic, UiTier::Full] {
            let items = build_items(&apply_filter(&binds, tier));
            assert!(
                items
                    .iter()
                    .any(|item| matches!(item.action, Action::Custom(FsAction::Lessfilter { .. })))
            );
        }
    }
}
