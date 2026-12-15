//! Shared mouse handling for fuzzy-picker overlays (`MenuOverlay`,
//! `SwitchViewOverlay`, `PreviewMenuOverlay`).

use std::time::{Duration, Instant};

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use matchmaker::ui::{OverlayEffect, QueryUI, Rect, ResultsUI};
use ratatui::layout::Position;

use crate::run::state::GLOBAL;

/// Outcome of [`PickerMouse::handle`].
pub enum PickerMouseEvent {
    /// Event was handled internally (or ignored / dismissed / passed through).
    Effect(OverlayEffect),
    /// User double-clicked a results row (the cursor has already jumped to it).
    Accept,
}

/// Mouse hit-testing and double-click state for picker overlays.
#[derive(Default)]
pub struct PickerMouse {
    last_click: Option<(u16, u32, Instant)>,
}

impl PickerMouse {
    pub fn reset(&mut self) {
        self.last_click = None;
    }

    pub fn handle(
        &mut self,
        mouse: MouseEvent,
        area: Rect,
        input_area: Option<Rect>,
        results_area: Rect,
        query: Option<&mut QueryUI>,
        results: &mut ResultsUI,
    ) -> PickerMouseEvent {
        let pos = Position::from((mouse.column, mouse.row));
        if !area.contains(pos) {
            return PickerMouseEvent::Effect(OverlayEffect::Passthrough);
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                results.cursor_prev();
            }
            MouseEventKind::ScrollDown => {
                results.cursor_next();
            }
            MouseEventKind::Down(MouseButton::Right) => {
                return PickerMouseEvent::Effect(OverlayEffect::Disable);
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let results_inner = results.config.frame.inner_of(results_area);
                if results_inner.contains(pos) {
                    let row = pos.y - results_inner.top();
                    if let Some(idx) = results.get_index_of_row(row) {
                        results.cursor_jump(idx);
                        let interval = Duration::from_millis(GLOBAL::cfg().mouse.double_click_ms);
                        let tracking = !interval.is_zero();
                        let double = tracking
                            && self
                                .last_click
                                .take()
                                .is_some_and(|(last_row, last_idx, at)| {
                                    last_row == row && last_idx == idx && at.elapsed() < interval
                                });
                        if double {
                            return PickerMouseEvent::Accept;
                        }
                        self.last_click = tracking.then(|| (row, idx, Instant::now()));
                    } else {
                        self.last_click = None;
                    }
                } else if let (Some(input), Some(query)) = (input_area, query)
                    && input.contains(pos)
                {
                    self.last_click = None;
                    let text_start_x = input.x + query.left();
                    if pos.x >= text_start_x {
                        query.set_at_visual_offset(pos.x - text_start_x);
                    } else {
                        query.set(None::<String>, 0);
                    }
                } else {
                    self.last_click = None;
                }
            }
            MouseEventKind::Drag(_) | MouseEventKind::Up(_) => {
                return PickerMouseEvent::Effect(OverlayEffect::Passthrough);
            }
            _ => {}
        }
        PickerMouseEvent::Effect(OverlayEffect::None)
    }
}
