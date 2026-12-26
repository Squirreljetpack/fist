//! The per-row item options sub-overlay.
//!
//! Owned by [`QueueOverlay`](crate::ui::queue_overlay::QueueOverlay) and
//! opened from a shared queue row (`ShowMenu`, ctrl-e), it edits that row's
//! [`QueueItem::options`](crate::run::queue::QueueItem) overrides while
//! keeping the queue overlay's exact size and state.
//!
//! An option with two or more choices is cycled in place. An option with at
//! most one choice is typed instead: a single choice is shown as a dim
//! placeholder and the value starts empty, so the choice documents the field
//! rather than setting it.

use crate::{
    run::{
        action::FsAction,
        queue::{
            QUEUE, QueueScope,
            options::{OptionSpec, specs_for},
        },
        state::TOAST,
    },
    ui::input::{InputWidget, InputWidgetConfig},
    utils::serde::frame_result,
};

use matchmaker::{
    action::Action,
    config::{FrameSetting, PartialFrameSetting, StyleSetting},
    ui::OverlayEffect,
};
use ratatui::{
    prelude::*,
    widgets::{Clear, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ItemOptionsConfig {
    #[serde(with = "frame_result")]
    pub frame: Result<FrameSetting, PartialFrameSetting>,
    /// Base style of an option row.
    pub item_style: StyleSetting,
    /// Style of the focused option row (label and gap; set `bg` for a full-row
    /// highlight).
    pub current_style: StyleSetting,
    /// Style of the focused option's value control.
    pub current_value_style: StyleSetting,
    /// Style of the focused option's help line and of a text option's
    /// placeholder.
    pub help_style: StyleSetting,
}

impl Default for ItemOptionsConfig {
    fn default() -> Self {
        Self {
            frame: Err(PartialFrameSetting {
                title: Some("Item options".into()),
                ..Default::default()
            }),
            item_style: StyleSetting::default(),
            current_style: StyleSetting {
                modifier: Modifier::BOLD,
                ..Default::default()
            },
            current_value_style: StyleSetting {
                fg: Some(Color::Black),
                bg: Some(Color::White),
                ..Default::default()
            },
            help_style: StyleSetting {
                fg: Some(Color::DarkGray),
                ..Default::default()
            },
        }
    }
}

/// What an action inside [`ItemOptionsOverlay`] asks [`QueueOverlay`] to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemOptionsEffect {
    None,
    Help,
}

/// A typed option: at most one choice, shown as a placeholder rather than a
/// value.
fn is_text(spec: &OptionSpec) -> bool {
    spec.choices.len() <= 1
}

/// The placeholder shown (dim) while a text option is empty.
fn placeholder(spec: &OptionSpec) -> Option<&str> {
    match spec.choices.as_slice() {
        [only] => Some(only.as_str()),
        _ => None,
    }
}

pub struct ItemOptionsOverlay {
    config: ItemOptionsConfig,
    specs: Vec<OptionSpec>,
    /// Effective value per spec (the row's override, or the spec default).
    values: Vec<String>,
    cursor: usize,
    /// First spec row drawn when the list does not fit.
    offset: usize,
    /// Inline editor for the focused text option.
    editing: Option<InputWidget>,
    target: Option<(QueueScope, usize)>,
}

impl ItemOptionsOverlay {
    pub fn new(config: ItemOptionsConfig) -> Self {
        Self {
            config,
            specs: Vec::new(),
            values: Vec::new(),
            cursor: 0,
            offset: 0,
            editing: None,
            target: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.target.is_some()
    }

    /// Open the item options for `(scope, row)`, resetting cursor and scroll.
    /// Returns `false`, leaving the sub-overlay closed, when the row has no
    /// options.
    pub fn open(
        &mut self,
        scope: QueueScope,
        row: usize,
    ) -> bool {
        self.target = Some((scope, row));
        self.cursor = 0;
        self.offset = 0;
        self.reload();
        self.is_active()
    }

    /// Close the sub-overlay and discard any active inline edit.
    pub fn close(&mut self) {
        self.target = None;
        self.specs.clear();
        self.values.clear();
        self.editing = None;
    }

    fn frame(&self) -> &FrameSetting {
        self.config.frame.as_ref().unwrap()
    }

    /// Rebuild the specs and effective values from the targeted row. A row
    /// without options, a stale target, or a row already in progress closes the
    /// overlay. Text options ignore the spec default and start empty.
    pub fn reload(&mut self) {
        if self
            .target
            .is_some_and(|(scope, row)| !QUEUE::scope_row_editable(scope, row))
        {
            self.close();
            return;
        }
        let specs = self
            .target
            .and_then(|(scope, row)| QUEUE::scope_kind(scope, row))
            .map(|kind| specs_for(&kind))
            .unwrap_or_default();
        if specs.is_empty() {
            self.close();
            return;
        }
        let overrides = self
            .target
            .and_then(|(scope, row)| QUEUE::scope_options(scope, row))
            .unwrap_or_default();
        self.values = specs
            .iter()
            .map(|spec| {
                overrides.get(spec.key()).cloned().unwrap_or_else(|| {
                    if is_text(spec) {
                        String::new()
                    } else {
                        spec.default.clone()
                    }
                })
            })
            .collect();
        self.specs = specs;
        self.editing = None;
        self.cursor = self.cursor.min(self.specs.len().saturating_sub(1));
        self.offset = self.offset.min(self.cursor);
    }

    /// Step the focused choice option by `dir` and store the override (or
    /// clear it when returned to the spec default). Text options are typed,
    /// not cycled.
    fn cycle(
        &mut self,
        dir: i32,
    ) {
        let Some(spec) = self.specs.get(self.cursor) else {
            return;
        };
        let choices = &spec.choices;
        if choices.len() < 2 {
            return;
        }
        let current = &self.values[self.cursor];
        let next = match choices.iter().position(|c| c == current) {
            Some(i) => (i as i32 + dir).rem_euclid(choices.len() as i32) as usize,
            None if dir >= 0 => 0,
            None => choices.len() - 1,
        };
        let value = choices[next].clone();
        if let Some((scope, row)) = self.target
            && !QUEUE::set_option(
                scope,
                row,
                spec.key(),
                (value != spec.default).then_some(value.clone()),
            )
        {
            self.close();
            TOAST::push_skipped();
            return;
        }
        self.values[self.cursor] = value;
    }

    /// Begin editing the focused text option, seeding the buffer with its
    /// current value and inserting `initial`.
    fn begin_edit(
        &mut self,
        initial: &str,
    ) {
        if self
            .target
            .is_some_and(|(scope, row)| !QUEUE::scope_row_editable(scope, row))
        {
            self.close();
            TOAST::push_skipped();
            return;
        }
        let mut input = InputWidget::new(InputWidgetConfig::default());
        input.set_value(self.values[self.cursor].clone());
        input.handle_paste(initial);
        self.editing = Some(input);
    }

    /// Store the inline editor's value on the row and leave edit mode. An
    /// empty value clears the override.
    fn commit_text(&mut self) {
        let Some(input) = self.editing.take() else {
            return;
        };
        let Some(spec) = self.specs.get(self.cursor) else {
            return;
        };
        let value = input.value();
        if let Some((scope, row)) = self.target
            && !QUEUE::set_option(
                scope,
                row,
                spec.key(),
                (!value.is_empty()).then_some(value.clone()),
            )
        {
            self.close();
            TOAST::push_skipped();
            return;
        }
        self.values[self.cursor] = value;
    }

    pub fn handle_input(
        &mut self,
        c: char,
    ) -> OverlayEffect {
        if self.editing.is_none() && c == 'q' {
            self.close();
            return OverlayEffect::None;
        }
        if self
            .target
            .is_some_and(|(scope, row)| !QUEUE::scope_row_editable(scope, row))
        {
            self.close();
            TOAST::push_skipped();
            return OverlayEffect::None;
        }
        if let Some(input) = &mut self.editing {
            input.handle_input(c);
            return OverlayEffect::None;
        }
        // type-to-edit: a printable char on a text option starts editing
        let typing = self.specs.get(self.cursor).is_some_and(is_text);
        if typing && !c.is_control() {
            let mut buf = [0u8; 4];
            self.begin_edit(c.encode_utf8(&mut buf));
            return OverlayEffect::None;
        }
        OverlayEffect::None
    }

    pub fn handle_paste(
        &mut self,
        content: &str,
    ) -> OverlayEffect {
        if content.is_empty() {
            return OverlayEffect::None;
        }
        if self
            .target
            .is_some_and(|(scope, row)| !QUEUE::scope_row_editable(scope, row))
        {
            self.close();
            TOAST::push_skipped();
            return OverlayEffect::None;
        }
        if let Some(input) = &mut self.editing {
            input.handle_paste(content);
            return OverlayEffect::None;
        }
        let typing = self.specs.get(self.cursor).is_some_and(is_text);
        if typing {
            self.begin_edit(content);
        }
        OverlayEffect::None
    }

    pub fn handle_action(
        &mut self,
        action: &Action<FsAction>,
    ) -> ItemOptionsEffect {
        if self.specs.is_empty() {
            self.close();
            return ItemOptionsEffect::None;
        }
        if self.editing.is_none()
            && matches!(
                action,
                Action::Accept | Action::Quit(_) | Action::Custom(FsAction::ShowMenu)
            )
        {
            self.close();
            return ItemOptionsEffect::None;
        }
        if self
            .target
            .is_some_and(|(scope, row)| !QUEUE::scope_row_editable(scope, row))
        {
            self.close();
            TOAST::push_skipped();
            return ItemOptionsEffect::None;
        }
        if self.editing.is_some() {
            match self.editing.as_mut().unwrap().handle_action(action) {
                Some(true) => self.commit_text(),
                Some(false) => self.editing = None,
                None => {}
            }
            return ItemOptionsEffect::None;
        }
        match action {
            Action::Up(x) => {
                self.cursor = self.cursor.saturating_sub(*x as usize);
            }
            Action::Down(x) => {
                self.cursor = (self.cursor + *x as usize).min(self.specs.len() - 1);
            }
            Action::ForwardChar | Action::Custom(FsAction::Advance | FsAction::Redo) => {
                self.cycle(1)
            }
            Action::BackwardChar | Action::Custom(FsAction::Back | FsAction::Undo) => {
                self.cycle(-1)
            }
            Action::Accept | Action::Quit(_) | Action::Custom(FsAction::ShowMenu) => {
                self.close();
            }
            Action::Custom(FsAction::Help) => return ItemOptionsEffect::Help,
            _ => {}
        }
        ItemOptionsEffect::None
    }

    pub fn draw(
        &mut self,
        frame: &mut matchmaker::ui::Frame,
        area: Rect,
    ) {
        frame.render_widget(Clear, area);
        let block = self.frame().as_block();
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if self.specs.is_empty() || inner.height == 0 || inner.width == 0 {
            return;
        }

        // reserve bottom lines for the focused option's help (1 blank gap + up
        // to 2 wrapped lines when height allows)
        let help_h: u16 = if inner.height >= 5 {
            3
        } else if inner.height >= 4 {
            2
        } else {
            0
        };
        let view_h = inner.height.saturating_sub(help_h) as usize;

        // keep the cursor inside the window, scrolling only when it leaves
        if view_h == 0 {
            self.offset = self.cursor;
        } else {
            if self.cursor < self.offset {
                self.offset = self.cursor;
            } else if self.cursor >= self.offset + view_h {
                self.offset = self.cursor + 1 - view_h;
            }
            self.offset = self.offset.min(self.specs.len().saturating_sub(view_h));
        }
        let offset = self.offset;
        let end = (offset + view_h).min(self.specs.len());

        let current_style: Style = self.config.current_style.into();
        let current_value_style: Style = self.config.current_value_style.into();
        let item_style: Style = self.config.item_style.into();
        let help_style: Style = self.config.help_style.into();

        let inner_w = inner.width as usize;
        let mut lines: Vec<Line> = Vec::with_capacity(end - offset);
        let mut edit_cursor: Option<(u16, u16)> = None;

        for i in offset..end {
            let spec = &self.specs[i];
            let label = spec.label.as_str();
            let label_w = label.width();
            let is_current = i == self.cursor;
            let row_style = if is_current {
                current_style
            } else {
                item_style
            };

            if is_current && let Some(input) = self.editing.as_mut() {
                let min_gap = 2usize;
                let avail = inner_w.saturating_sub(label_w + min_gap).max(1) as u16;
                input.update_width(avail);
                input.scroll_to_cursor();
                let rendered = input.inner.render().to_string();
                let field_w = (rendered.width() as u16 + 1).max(4).min(avail);
                let pad_right = (field_w as usize).saturating_sub(rendered.width());
                let field = format!("{rendered}{}", " ".repeat(pad_right));
                let gap = inner_w.saturating_sub(label_w + field_w as usize);
                let x = (label_w + gap) as u16 + input.inner.cursor_rel_offset();
                edit_cursor = Some((x, (i - offset) as u16));
                lines.push(Line::from(vec![
                    Span::styled(label, row_style),
                    Span::styled(" ".repeat(gap), row_style),
                    Span::styled(field, current_value_style),
                ]));
            } else {
                let value = &self.values[i];
                let (val_text, val_style) = if is_current {
                    if !is_text(spec) {
                        (format!("< {value} >"), current_value_style)
                    } else if !value.is_empty() {
                        (format!(" {value} "), current_value_style)
                    } else if let Some(ph) = placeholder(spec) {
                        (format!(" {ph} "), current_value_style.patch(help_style))
                    } else {
                        ("    ".to_string(), current_value_style)
                    }
                } else if value.is_empty() && is_text(spec) {
                    (
                        placeholder(spec).unwrap_or("").to_string(),
                        row_style.patch(help_style),
                    )
                } else {
                    (value.clone(), row_style)
                };
                let mut gap = inner_w.saturating_sub(label_w + val_text.width());
                if gap == 0 && !val_text.is_empty() {
                    gap = 1;
                }
                lines.push(Line::from(vec![
                    Span::styled(label, row_style),
                    Span::styled(" ".repeat(gap), row_style),
                    Span::styled(val_text, val_style),
                ]));
            }
        }

        let list_area = Rect {
            height: view_h as u16,
            ..inner
        };
        frame.render_widget(Paragraph::new(lines), list_area);

        if help_h >= 2 {
            let help = self.specs.get(self.cursor).map_or("", |s| s.help.as_str());
            let help_area = Rect {
                y: inner.y + view_h as u16 + 1,
                height: help_h - 1,
                ..inner
            };
            frame.render_widget(
                Paragraph::new(help)
                    .style(help_style)
                    .wrap(Wrap { trim: true }),
                help_area,
            );
        }

        if let Some((x, y)) = edit_cursor {
            let pos = Position::new(
                (inner.x + x).min(inner.right().saturating_sub(1)),
                inner.y + y,
            );
            frame.set_cursor_position(pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        abspath::AbsPath,
        menu::MenuActions,
        run::{
            queue::{QUEUE_STATE, QueueItem},
            state::MENU_ACTIONS,
        },
    };
    use matchmaker_partial::Apply;
    use ratatui::{Terminal, backend::TestBackend};

    fn test_config() -> ItemOptionsConfig {
        let mut cfg = ItemOptionsConfig::default();
        if let Err(partial) = cfg.frame {
            let mut full = matchmaker::config::OverlayConfig::default().frame;
            full.apply(partial);
            cfg.frame = Ok(full);
        }
        cfg
    }

    #[test]
    fn choice_and_text_options_edit_and_clear_defaults() {
        // The overlay targets a row in the process-global queue; hold the queue
        // test lock so other modules cannot shift that row mid-test.
        let _guard = crate::run::queue::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let actions: MenuActions = toml::from_str(
            r#"
            [custom_q]
            command = "print('ok')"
            strategy = "Queue"
            [[custom_q.options]]
            key = "mode"
            label = "Mode"
            choices = ["fast", "balanced", "thorough"]
            default = "balanced"
            help = "Execution mode"
            [[custom_q.options]]
            key = "tag"
            label = "Tag"
            choices = ["enter tag..."]
            help = "Optional tag"
            [[custom_q.options]]
            key = "note"
            label = "Note"
            choices = []
            help = "Free-form note"
            "#,
        )
        .unwrap();
        let _ = MENU_ACTIONS.set(std::sync::Arc::new(actions));

        let row = {
            let mut state = QUEUE_STATE.lock().unwrap();
            state.shared.push(QueueItem::new(
                "custom_q".into(),
                AbsPath::new("/tmp/item_opts_test"),
            ));
            state.shared.len() - 1
        };

        let mut overlay = ItemOptionsOverlay::new(test_config());
        overlay.open(QueueScope::Shared, row);
        assert!(overlay.is_active());
        assert_eq!(overlay.values, vec!["balanced", "", ""]);

        // cycle forward via ForwardChar (what overlays receive for Advance) -> "thorough"
        overlay.handle_action(&Action::ForwardChar);
        assert_eq!(
            QUEUE::scope_options(QueueScope::Shared, row)
                .unwrap()
                .get("mode")
                .map(String::as_str),
            Some("thorough")
        );

        // cycle backward via BackwardChar (what overlays receive for Back) -> back to "balanced"
        overlay.handle_action(&Action::BackwardChar);
        assert!(
            QUEUE::scope_options(QueueScope::Shared, row)
                .unwrap()
                .get("mode")
                .is_none()
        );

        // move to text option with placeholder and type "hi"
        overlay.handle_action(&Action::Down(1));
        overlay.handle_input('h');
        overlay.handle_input('i');
        overlay.handle_action(&Action::Accept);
        assert_eq!(
            QUEUE::scope_options(QueueScope::Shared, row)
                .unwrap()
                .get("tag")
                .map(String::as_str),
            Some("hi")
        );

        // render smoke test (focused text row + unfocused choice row)
        let mut term = Terminal::new(TestBackend::new(60, 14)).unwrap();
        term.draw(|f| overlay.draw(f, Rect::new(0, 0, 60, 14)))
            .unwrap();
        let rendered: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(rendered.contains(" hi "), "{rendered}");

        overlay.handle_action(&Action::Up(1));
        term.draw(|f| overlay.draw(f, Rect::new(0, 0, 60, 14)))
            .unwrap();
        let rendered: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(rendered.contains("< balanced >"), "{rendered}");

        overlay.close();
        assert!(!overlay.is_active());

        QUEUE_STATE
            .lock()
            .unwrap()
            .shared
            .retain(|i| i.kind != "custom_q");
    }
}
