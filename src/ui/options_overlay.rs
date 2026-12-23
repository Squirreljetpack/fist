use crate::{
    aliases::RenderCtx,
    run::{
        FsView,
        action::FsAction,
        item::PathItem,
        policy::UiTier,
        state::{GLOBAL, STACK, policy, sort},
    },
    utils::{serde::frame_result, text::bold_indices},
};

use cba::bum::UsizeExt;
use fist_types::{When, filters::*};
use matchmaker::{
    action::Action,
    config::{FrameSetting, OverlayLayoutSettings, PartialFrameSetting},
    render::MMState,
    ui::{Overlay, OverlayEffect, utils},
};

use ratatui::{
    prelude::*,
    widgets::{Clear, Paragraph},
};

// todo: support compact
const VIEW_WIDTH: u16 = const { 4 + 17 + 1 };

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OptionsBaseConfig {
    #[serde(with = "frame_result")]
    pub frame: Result<FrameSetting, PartialFrameSetting>,
    pub item_fg: Color,
    pub item_modifier: Modifier,
    pub alignment: HorizontalAlignment,
}

#[derive(Default, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OptionsViewConfig {
    pub frame: FrameSetting,
    pub alignment: Option<HorizontalAlignment>,
}

impl Default for OptionsBaseConfig {
    fn default() -> Self {
        let frame = PartialFrameSetting {
            title: Some("Options".into()),
            ..Default::default()
        };
        Self {
            frame: Err(frame),
            item_fg: Color::DarkGray,
            item_modifier: Default::default(),
            alignment: Default::default(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OptionsConfig {
    #[serde(flatten)]
    pub base: OptionsBaseConfig,
    pub filter: OptionsViewConfig,
    pub sort: OptionsViewConfig,
    pub view: OptionsViewConfig,
    pub mode: OptionsViewConfig,
}

impl OptionsConfig {
    pub fn into_tuple(self) -> (OptionsBaseConfig, [OptionsViewConfig; 4]) {
        (self.base, [self.filter, self.sort, self.view, self.mode])
    }
}

#[derive(Default)]
pub struct OptionsOverlay {
    cursor: [usize; 2], // [view_index, item_index]
    view_lens: [usize; 4],
    config: OptionsBaseConfig,
    pub configs: [OptionsViewConfig; 4],
    area: Rect, // inner area
}

/// Renders a horizontal mural of paragraphs, declared in [`OptionsOverlay::make_widgets`]
impl OptionsOverlay {
    pub fn new(config: OptionsConfig) -> Self {
        let (config, configs) = config.into_tuple();
        Self {
            config,
            configs,
            ..Default::default()
        }
    }

    pub fn frame(&self) -> &FrameSetting {
        self.config.frame.as_ref().unwrap()
    }

    pub fn item_style(&self) -> Style {
        Style::default()
            .add_modifier(self.config.item_modifier)
            .fg(self.config.item_fg)
    }

    pub fn height(&self) -> u16 {
        self.view_lens
            .iter()
            .max()
            .map(|v| *v as u16 + 2)
            .unwrap_or(2)
            + self.frame().height()
    }
    pub fn width(&self) -> u16 {
        self.view_lens.iter().filter(|&&v| v != 0).count() as u16 * VIEW_WIDTH
            + self.frame().width()
    }
    pub fn num_views(&self) -> usize {
        self.view_lens.iter().filter(|&&v| v > 0).count()
    }

    pub fn handle_action_nav(
        &mut self,
        action: &Action<FsAction>,
    ) -> OverlayEffect {
        let num_views = self.view_lens.len();
        if num_views == 0 {
            return OverlayEffect::Disable;
        }
        let mut down = false;

        match action {
            Action::Up(_) | Action::Down(_) => {
                down = matches!(action, Action::Down(_));
                let max_y = self.view_lens[self.cursor[0]].saturating_sub(1);
                if down {
                    self.cursor[1] = (self.cursor[1] + 1).min(max_y);
                } else {
                    self.cursor[1].ssub(1);
                }
            }
            Action::ForwardChar => {
                // Right
                self.cursor[0] = (self.cursor[0] + 1) % num_views;
                while self.view_lens[self.cursor[0]] == 0 {
                    self.cursor[0] = (self.cursor[0] + 1) % num_views;
                }
            }
            Action::BackwardChar => {
                // Left
                self.cursor[0].wsub(1, num_views);

                while self.view_lens[self.cursor[0]] == 0 {
                    self.cursor[0].wsub(1, num_views);
                }
            }
            Action::Accept => self.toggle_selected_option(),
            Action::Quit(_) => return OverlayEffect::Disable,
            _ => return crate::run::action::overlay_fallback(action),
        }

        // Cap cursor-y to view length and skip inactive items
        let max_y = self.view_lens[self.cursor[0]].saturating_sub(1);
        self.cursor[1] = self.cursor[1].min(max_y);
        while self.on_inactive_y() {
            if down {
                if self.cursor[1] < max_y {
                    self.cursor[1] += 1;
                } else {
                    self.cursor[1] = self.cursor[1].saturating_sub(1);
                    break;
                }
            } else if self.cursor[1] > 0 {
                self.cursor[1] -= 1;
            } else {
                break;
            }
        }
        OverlayEffect::None
    }

    // ----------------- MAKE WIDGETS -------------------------------

    /// The sort orders the modal lists. Other views hide atime, which takes
    /// over the mtime row while it is the active sort. SQL-sorted db views
    /// instead hide mtime — reachable via the sort keys with no row of its
    /// own — and give atime a row above size.
    fn sort_orders(&self) -> Vec<SortOrder> {
        STACK::with_current(|p| {
            let sql_db = matches!(
                p,
                FsView::Files { .. } | FsView::Folders { .. } | FsView::Programs { .. }
            );
            p.sort_options()
                .iter()
                .copied()
                .filter(|so| {
                    !matches!(
                        (sql_db, so),
                        (true, SortOrder::mtime) | (false, SortOrder::atime)
                    )
                })
                .collect()
        })
    }

    // Returns Vec<Span> for sort options
    // Returns items as Vec<(Vec<Span>, bool)> so make_widgets can add checkboxes
    fn get_sort_items(&self) -> Vec<(Vec<Span<'static>>, Option<bool>)> {
        let (current_sort_order, db) = STACK::with_current(|p| {
            // SQL-sorted db views use name/count/frecency labels; Stash is
            // nucleo-sorted like Nav/fd and uses the plain labels
            let db = matches!(
                p,
                FsView::Files { .. } | FsView::Folders { .. } | FsView::Programs { .. }
            );
            (p.sort_order(), db)
        });
        // the view's options are the list: non-db views hide atime (it
        // replaces the mtime row's label while it is the active sort), db
        // views list atime above size and hide mtime
        self.sort_orders()
            .iter()
            .map(|so| {
                // while atime is active, the mtime row shows 'atime' and
                // stays checked — the two share one time slot; the db
                // atime row is a row of its own
                let label = if *so == SortOrder::mtime && current_sort_order == SortOrder::atime {
                    "atime"
                } else {
                    so.label(db)
                };
                // the time rows highlight their second letter — the 't' in
                // mtime/atime — the cycle key; other rows keep their first
                let spans = bold_indices(
                    label,
                    if *so == SortOrder::mtime || (db && *so == SortOrder::atime) {
                        [1]
                    } else {
                        [0]
                    },
                    self.item_style(),
                );
                let checked = *so == current_sort_order
                    || (*so == SortOrder::mtime && current_sort_order == SortOrder::atime);
                (spans, Some(checked))
            })
            .collect()
    }

    // active or not
    fn get_visibility_items(&self) -> Vec<(Vec<Span<'static>>, Option<bool>)> {
        let vis = STACK::visibility();

        let hidden_label = if vis.hidden_only {
            let label = if vis.files {
                "Hidden+files"
            } else if vis.dirs {
                "Hidden+dirs"
            } else {
                "Hidden only"
            };
            bold_indices(label, [0], self.item_style())
        } else if vis.hidden {
            bold_indices("hidden (H)", [0, 8], self.item_style())
        } else {
            bold_indices("hidden", [0], self.item_style())
        };

        let dirs_label = if STACK::in_rg() {
            Default::default()
        } else {
            if vis.dirs {
                (bold_indices("Dirs", [0], self.item_style()), Some(true))
            } else if vis.files {
                (bold_indices("Files", [0], self.item_style()), Some(true))
            } else {
                (
                    bold_indices("Dirs/Files", [0, 5], self.item_style()),
                    Some(false),
                )
            }
        };
        let custom = STACK::with_current(|p| matches!(p, FsView::Custom { .. }));
        let mut ret = vec![(hidden_label, Some(vis.hidden || vis.hidden_only))];
        if !custom {
            ret.push((
                bold_indices("Ignore", [0], self.item_style()),
                Some(vis.ignore),
            ));
        }
        ret.push(dirs_label);
        ret.push((bold_indices("all", [0], self.item_style()), Some(vis.all())));
        if STACK::with_current(|p| matches!(p, FsView::Find { .. } | FsView::Search { .. })) {
            ret.push((
                bold_indices("follow symlinks", [0], self.item_style()),
                Some(vis.follow),
            ));
        }

        ret
    }

    // Returns Vec<Span> for sort options
    // Returns items as Vec<(Vec<Span>, bool)> so make_widgets can add checkboxes
    fn get_view_items(&self) -> Vec<(Vec<Span<'static>>, Option<bool>)> {
        STACK::with_current(|p| match p {
            FsView::Search {
                context: [before, after],
                case,
                one_line,
                fixed_strings,
                ..
            } => {
                // build context info line
                let mut context = vec![];
                let c = format!("[{before}, {after}] ").into();
                context.push(c);
                let mut hint = bold_indices("(B, D)", [1, 4], self.item_style())
                    .into_iter()
                    .map(|s| s.patch_style(Style::new().italic()))
                    .collect();
                context.append(&mut hint);

                let inc_context = bold_indices("+Context", [1], self.item_style());
                let dec_context = bold_indices("-context", [1], self.item_style());

                let sep = vec![];
                let case_str = match case {
                    When::Always => "case",
                    When::Auto => "Smart case",
                    When::Never => "case",
                };
                let single = bold_indices("1-line", [0], self.item_style());
                let regex = bold_indices("regex", [0], self.item_style());

                vec![
                    (context, None),
                    (inc_context, None),
                    (dec_context, None),
                    (sep, None),
                    (
                        bold_indices(case_str, [case_str.len() - 1], self.item_style()),
                        (*case).into(),
                    ),
                    (single, Some(*one_line)),
                    (regex, Some(!*fixed_strings)),
                ]
            }
            _ => vec![],
        })
    }

    fn mode_label() -> Option<&'static str> {
        let non_full = policy::entered_non_full();
        STACK::with_current(|p| match p {
            FsView::Mounts { allow_exec, .. } => {
                if *allow_exec {
                    Some("exec")
                } else if non_full {
                    Some(policy::active_tier().as_str())
                } else {
                    Some("simple")
                }
            }
            _ if non_full => Some(policy::active_tier().as_str()),
            _ => None,
        })
    }

    fn get_mode_items(&self) -> Vec<(Vec<Span<'static>>, Option<bool>)> {
        let Some(label) = Self::mode_label() else {
            return vec![];
        };
        let mut spans = bold_indices("keys: ", [0], self.item_style());
        spans.push(Span::raw(label));
        vec![(spans, None)]
    }

    fn cycle_mode(&self) {
        let non_full = policy::entered_non_full();
        STACK::with_current_mut(|p| match p {
            FsView::Mounts { allow_exec, .. } if !non_full => {
                *allow_exec = !*allow_exec;
            }
            FsView::Mounts { allow_exec, .. } => {
                if *allow_exec {
                    *allow_exec = false;
                    policy::set_active_tier(UI_TIERS[0]);
                } else {
                    let active = policy::active_tier();
                    let idx = UI_TIERS.iter().position(|&t| t == active).unwrap_or(0);
                    if idx + 1 == UI_TIERS.len() {
                        *allow_exec = true;
                    } else {
                        policy::set_active_tier(UI_TIERS[idx + 1]);
                    }
                }
            }
            _ if non_full => {
                let active = policy::active_tier();
                let idx = UI_TIERS.iter().position(|&t| t == active).unwrap_or(0);
                policy::set_active_tier(UI_TIERS[(idx + 1) % UI_TIERS.len()]);
            }
            _ => {}
        });
        crate::run::reload::sync_mode();
    }

    fn on_inactive_y(&self) -> bool {
        let [x, y] = self.cursor;
        assert!(self.view_lens[x] != 0);

        match x {
            2 => matches!(y, 0 | 3),
            // the sort view only lists orders the current view supports,
            // so no row is inactive there
            _ => false,
        }
    }

    // make_widgets now just prepends checkboxes and handles cursor styling
    fn make_widgets(&self) -> Vec<Paragraph<'static>> {
        let make_view = |view_idx: usize, items: &[(Vec<Span<'static>>, Option<bool>)]| {
            let max_width = items
                .iter()
                .map(|(spans, checked)| {
                    let mut width = 0;

                    if let Some(checked) = checked {
                        width += 4; // "[x] " or "[ ] "
                    }

                    for span in spans {
                        width += span.width()
                    }

                    width
                })
                .max()
                .unwrap_or(0);

            let alignment = self.configs[view_idx]
                .alignment
                .unwrap_or(self.config.alignment);

            let lines: Vec<Line> = items
                .iter()
                .enumerate()
                .map(|(idx, (spans, checked))| {
                    let mut line_spans = vec![];

                    if let Some(checked) = checked {
                        line_spans.push(Span::raw(if *checked { "[x] " } else { "[ ] " }))
                    }

                    line_spans.extend(spans.clone());

                    let mut line = Line::from(line_spans).alignment(alignment);

                    let right_pad = max_width.saturating_sub(line.width());
                    if right_pad > 0 {
                        let padding = " ".repeat(right_pad);
                        line.spans.push(Span::raw(padding));
                    }

                    if view_idx == self.cursor[0] && idx == self.cursor[1] {
                        line = line.patch_style(Style::default().add_modifier(Modifier::BOLD));
                    }

                    line
                })
                .collect();

            Paragraph::new(lines).block(self.configs[view_idx].frame.as_static_block())
        };

        let mut widgets = vec![];
        for (i, x) in [
            self.get_visibility_items(),
            self.get_sort_items(),
            self.get_view_items(),
            self.get_mode_items(),
        ]
        .iter()
        .enumerate()
        {
            if self.view_lens[i] > 0 {
                let view = make_view(i, x);
                widgets.push(view);
            }
        }

        widgets
    }

    // --------------------------------------------------------------

    /// Handler for cursor selection
    fn toggle_selected_option(&mut self) {
        let [x, y] = self.cursor;
        let mut refilter = false;
        let mut reload = false;

        match x {
            // visibility view
            0 => {
                let custom = STACK::with_current(|p| matches!(p, FsView::Custom { .. }));
                reload = STACK::with_current_mut(|p| {
                    if let Some(vis) = p.vis_mut() {
                        let before = *vis;
                        // Custom omits the Ignore row, shifting dirs/files and all up.
                        let row = if custom {
                            match y {
                                0 => 0,
                                1 => 2,
                                2 => 3,
                                _ => return false,
                            }
                        } else {
                            y
                        };
                        if !matches!(row, 2 | 3 | 4) {
                            vis.set_all(false);
                        }
                        match row {
                            0 => {
                                (vis.hidden, vis.hidden_only) = if vis.hidden_only {
                                    (false, false)
                                } else if vis.hidden {
                                    (false, true)
                                } else {
                                    (true, false)
                                };
                            }
                            1 => vis.ignore = !vis.ignore,
                            2 => {
                                if vis.files {
                                    vis.files = false;
                                } else {
                                    vis.dirs = !vis.dirs;
                                }
                            }
                            3 => vis.toggle_all(),
                            4 => vis.follow = !vis.follow,
                            _ => {}
                        }
                        *vis != before
                    } else {
                        false
                    }
                });
            }

            // sort view: the view is the source of truth for sort
            1 => {
                let orders = self.sort_orders();
                let sql_db = STACK::with_current(|p| {
                    matches!(
                        p,
                        FsView::Files { .. } | FsView::Folders { .. } | FsView::Programs { .. }
                    )
                });
                let shows_metadata = !STACK::with_current(FsView::is_externally_sorted);
                refilter = STACK::with_current_mut(|p| {
                    if let Some(&new_sort_order) = orders.get(y) {
                        let current = *p.sort_mut();
                        let target = if sql_db {
                            if current == new_sort_order {
                                SortOrder::mtime
                            } else {
                                new_sort_order
                            }
                        } else if new_sort_order == SortOrder::mtime {
                            if matches!(current, SortOrder::atime | SortOrder::mtime)
                                && sort::take_hide_metadata(p)
                            {
                                return true;
                            }
                            match current {
                                SortOrder::mtime => SortOrder::atime,
                                SortOrder::atime => SortOrder::none,
                                _ => SortOrder::mtime,
                            }
                        } else if current == new_sort_order {
                            if sort::take_hide_metadata(p) {
                                return true;
                            }
                            SortOrder::none
                        } else {
                            new_sort_order
                        };
                        let target = if p.sort_options().contains(&target) {
                            target
                        } else {
                            SortOrder::none
                        };
                        let changed = target != *p.sort_mut();
                        *p.sort_mut() = target;
                        changed
                    } else {
                        false
                    }
                });
            }

            2 => {
                STACK::with_current_mut(|p| match p {
                    FsView::Search {
                        context,
                        case,
                        one_line,
                        fixed_strings,
                        ..
                    } => {
                        reload = true;
                        match y {
                            1 => {
                                context[0] += 1;
                                context[1] += 1;
                            }
                            2 => {
                                reload = *context != [0, 0];
                                context[0].ssub(1);
                                context[1].ssub(1);
                            }
                            4 => case.cycle(),
                            5 => *one_line = !(*one_line),
                            6 => *fixed_strings = !(*fixed_strings),
                            _ => {}
                        }
                    }

                    _ => {}
                });
            }

            3 if y == 0 => self.cycle_mode(),

            _ => {}
        }
        if refilter {
            GLOBAL::send_action(FsAction::Refilter);
        };
        if reload {
            GLOBAL::send_action(FsAction::Reload);
        }
    }
}

const UI_TIERS: [UiTier; 5] = [
    UiTier::Restricted,
    UiTier::Basic,
    UiTier::Standard,
    UiTier::Locked,
    UiTier::Full,
];

impl Overlay<FsAction, PathItem, RenderCtx> for OptionsOverlay {
    fn handle_input(
        &mut self,
        c: char,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        let mut refilter = false;
        let mut reload = false;

        match c {
            'q' => return OverlayEffect::Disable,

            'k' if self.view_lens[3] > 0 => self.cycle_mode(),

            // context keys. The rg view shows the context view alongside
            // the sort and visibility views, and 'c' (a sort key on db
            // views) and 'd'/'D' (dirs/files visibility keys) collide
            // with those views' keys, so they must be dispatched first.
            'b' | 'B' | 'd' | 'D' | 'c' | 'C' | 'e' | '1' | 'r' if self.view_lens[2] > 0 => {
                reload = true;
                STACK::with_current_mut(|p| match p {
                    FsView::Search {
                        context,
                        case,
                        one_line,
                        fixed_strings,
                        ..
                    } => match c {
                        'b' => reload = context[0].ssub(1),
                        'B' => context[0] += 1,
                        'd' => reload = context[1].ssub(1),
                        'D' => context[1] += 1,
                        'c' => {
                            reload = *context != [0, 0];
                            context[0].ssub(1);
                            context[1].ssub(1);
                        }
                        'C' => {
                            context[0] += 1;
                            context[1] += 1;
                        }

                        'e' => case.cycle(),
                        '1' => *one_line = !(*one_line),
                        'r' => *fixed_strings = !(*fixed_strings),

                        _ => reload = false,
                    },
                    _ => reload = false,
                });
            }

            // time-sort cycle key (the highlighted 't'):
            // For SQL db views (Files/Folders/Programs), 't' toggles atime:
            // non-atime -> atime, atime -> mtime (unset / insertion order).
            // For other views: any other sort -> mtime, mtime -> atime, atime -> none.
            // If HideMetadata is set on an active mtime/atime sort, first press unhides metadata.
            't' if self.view_lens[1] > 0 => {
                let sql_db = STACK::with_current(|p| {
                    matches!(
                        p,
                        FsView::Files { .. } | FsView::Folders { .. } | FsView::Programs { .. }
                    )
                });
                let shows_metadata = !STACK::with_current(FsView::is_externally_sorted);
                refilter = STACK::with_current_mut(|p| {
                    let current = p.sort_order();
                    let target = if sql_db {
                        if current == SortOrder::atime {
                            SortOrder::mtime
                        } else {
                            SortOrder::atime
                        }
                    } else {
                        if matches!(current, SortOrder::atime | SortOrder::mtime)
                            && sort::take_hide_metadata(p)
                        {
                            return true;
                        }
                        match current {
                            SortOrder::mtime => SortOrder::atime,
                            SortOrder::atime => SortOrder::none,
                            _ => SortOrder::mtime,
                        }
                    };
                    let target = if p.sort_options().contains(&target) {
                        target
                    } else {
                        SortOrder::none
                    };
                    let changed = target != *p.sort_mut();
                    *p.sort_mut() = target;
                    changed
                });
            }

            // follow toggle (visibility column, Find and Search panes; dispatched
            // before the sort arm because db views use 'f' for frecency)
            'f' if self.view_lens[0] > 0
                && STACK::with_current(|p| {
                    matches!(p, FsView::Find { .. } | FsView::Search { .. })
                }) =>
            {
                reload = STACK::with_current_mut(|p| {
                    if let Some(vis) = p.vis_mut() {
                        vis.follow = !vis.follow;
                        true
                    } else {
                        false
                    }
                });
            }

            // sort toggles: write the view's sort, dispatch Refilter.
            // db views (Files/Folders/Programs) label their sorts name/atime/
            // count/frecency and key them n/c/f; other views key name/size
            // n/s. Toggling an active sort off lands on mtime (insertion
            // order, no row) on SQL db views, the default frecency
            // elsewhere.
            'n' | 's' | 'c' | 'f' if self.view_lens[1] > 0 => {
                let (is_db, sql_db) = STACK::with_current(|p| {
                    let sql_db = matches!(
                        p,
                        FsView::Files { .. } | FsView::Folders { .. } | FsView::Programs { .. }
                    );
                    (sql_db || matches!(p, FsView::Stash { .. }), sql_db)
                });
                let named = match (c, is_db) {
                    ('n', _) => SortOrder::name,
                    ('s', false) => SortOrder::size,
                    ('c', true) => SortOrder::size,
                    ('f', true) => SortOrder::none,
                    _ => return OverlayEffect::None,
                };
                // keys target their named order when the view supports it,
                // else fall back to none ('s' on an rg view toggles none)
                let target = STACK::with_current(|p| {
                    if p.sort_options().contains(&named) {
                        named
                    } else {
                        SortOrder::none
                    }
                });
                refilter = STACK::with_current_mut(|p| {
                    let on_target = p.sort_order() == target;
                    let unhide = on_target && sort::take_hide_metadata(p);
                    if unhide {
                        return true;
                    }
                    let sort = p.sort_mut();
                    // SQL db views: the 'other' state is insertion
                    // order (mtime), shown with no row checked
                    let new_sort = if on_target && sql_db {
                        SortOrder::mtime
                    } else if on_target {
                        SortOrder::none
                    } else {
                        target
                    };
                    let changed = new_sort != *sort;
                    *sort = new_sort;
                    changed
                });
            }

            // visibility toggles
            'h' | 'H' | 'I' | 'd' | 'D' | 'F' | 'a' if self.view_lens[0] > 0 => {
                let in_rg = STACK::in_rg();
                let custom = STACK::with_current(|p| matches!(p, FsView::Custom { .. }));
                if custom && c == 'I' {
                    return OverlayEffect::None;
                }
                reload = STACK::with_current_mut(|p| {
                    if let Some(vis) = p.vis_mut() {
                        let before = *vis;
                        if !matches!(c, 'D' | 'F' | 'a') {
                            vis.set_all(false);
                        }
                        match c {
                            // 'a' is the highlighted key of the 'all' row
                            'a' => vis.toggle_all(),
                            'h' => (vis.hidden, vis.hidden_only) = (!vis.hidden, false),
                            'H' => {
                                (vis.hidden, vis.hidden_only) = (false, !vis.hidden_only);
                            }
                            'd' | 'D' => {
                                if !in_rg {
                                    vis.dirs = !vis.dirs;
                                    if vis.dirs {
                                        vis.files = false;
                                    }
                                }
                            }
                            'F' => {
                                if !in_rg {
                                    vis.files = !vis.files;
                                    if vis.files {
                                        vis.dirs = false;
                                    }
                                }
                            }
                            'I' => vis.ignore = !vis.ignore,
                            _ => {}
                        }
                        *vis != before
                    } else {
                        false
                    }
                });
            }

            // any other key is a no-op: refilter only fires when a key
            // actually changed visibility or sort
            _ => {}
        }

        if refilter {
            GLOBAL::send_action(FsAction::Refilter);
        };
        if reload {
            GLOBAL::send_action(FsAction::Reload);
        }

        OverlayEffect::None
    }

    fn on_enable(
        &mut self,
        _area: &Rect,
        _state: &mut MMState<'_, PathItem, RenderCtx>,
    ) {
        self.view_lens[0] = if STACK::with_current(|x| x.supports_vis()) {
            self.get_visibility_items().len()
        } else {
            0
        };

        self.view_lens[1] = if STACK::with_current(|x| x.supports_sort()) {
            self.get_sort_items().len()
        } else {
            0
        };

        self.view_lens[2] = self.get_view_items().len();

        self.view_lens[3] = self.get_mode_items().len();

        self.cursor = [
            self.view_lens
                .iter()
                .position(|l| *l > 0)
                .unwrap_or_default(),
            0,
        ];
        while self.on_inactive_y() {
            self.cursor[1] += 1;
        }

        log::debug!(
            "Filter: lens: {:?}, cursor: {:?}",
            self.view_lens,
            self.cursor
        );
    }

    fn handle_action(
        &mut self,
        action: &Action<FsAction>,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) -> OverlayEffect {
        if let Action::Custom(FsAction::Help) = action {
            crate::run::register::request_overlay_help(
                crate::run::register::OverlayHelp::Options,
                state,
            );
            return OverlayEffect::Disable;
        }
        self.handle_action_nav(action)
    }

    fn area(
        &mut self,
        ui_area: &Rect,
        layout: &OverlayLayoutSettings,
    ) {
        self.area =
            utils::default_area([self.width().into(), self.height().into()], layout, ui_area);
        log::trace!("Computed filters overlay dimensions: {:?}", self.area);
    }

    fn draw(
        &mut self,
        frame: &mut matchmaker::ui::Frame,
    ) {
        let area = self.area;
        frame.render_widget(Clear, area);

        let widgets = self.make_widgets();
        if widgets.is_empty() {
            return;
        }

        // make layout of constant width views
        let constraints: Vec<Constraint> = (0..widgets.len())
            .map(|_| Constraint::Length(VIEW_WIDTH))
            .collect();

        let inner_area = self.frame().as_block().inner(area);

        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(constraints)
            .split(inner_area);

        for (i, widget) in widgets.into_iter().enumerate() {
            frame.render_widget(widget, chunks[i]);
        }

        frame.render_widget(self.frame().as_block(), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abspath::AbsPath;
    use crate::run::state::{HideMetadata, STORE};

    #[test]
    fn test_options_overlay_cursor_clamping() {
        let mut overlay = OptionsOverlay {
            view_lens: [4, 3, 0, 0],
            cursor: [0, 0],
            ..Default::default()
        };

        // Down multiple times past 4 items (indices 0..3)
        for _ in 0..10 {
            overlay.handle_action_nav(&Action::Down(1));
        }
        assert_eq!(overlay.cursor[1], 3);

        // Switch right to view 1 (length 3, indices 0..2)
        overlay.handle_action_nav(&Action::ForwardChar);
        assert_eq!(overlay.cursor[0], 1);
        assert_eq!(overlay.cursor[1], 2);
    }

    #[test]
    fn test_options_overlay_sql_db_sort_toggling() {
        GLOBAL::init_test_senders();
        STACK::init(FsView::Files {
            sort: SortOrder::none,
            input: (String::new(), 0),
        });

        let mut overlay = OptionsOverlay::default();
        let orders = overlay.sort_orders();
        assert_eq!(
            orders,
            vec![
                SortOrder::name,
                SortOrder::atime,
                SortOrder::size,
                SortOrder::none
            ]
        );

        overlay.view_lens = [0, orders.len(), 0, 0];
        // Position on 'atime' row (index 1)
        overlay.cursor = [1, 1];

        // Enter on 'atime' sets sort to atime
        overlay.handle_action_nav(&Action::Accept);
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::atime);

        // Enter again on 'atime' unsets sort to mtime (insertion order)
        overlay.handle_action_nav(&Action::Accept);
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::mtime);

        // Enter again sets back to atime
        overlay.handle_action_nav(&Action::Accept);
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::atime);
    }

    #[test]
    fn test_options_overlay_stash_sort_cycling() {
        GLOBAL::init_test_senders();
        STACK::init(FsView::new_stash("test-stash".into()));

        let mut overlay = OptionsOverlay::default();
        let orders = overlay.sort_orders();
        assert_eq!(
            orders,
            vec![
                SortOrder::name,
                SortOrder::mtime,
                SortOrder::size,
                SortOrder::none
            ]
        );

        overlay.view_lens = [0, orders.len(), 0, 0];
        // Position on 'mtime' row (index 1)
        overlay.cursor = [1, 1];

        // Stash starts on SortOrder::none. Enter on mtime sets sort to mtime
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::none);
        overlay.handle_action_nav(&Action::Accept);
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::mtime);

        // Enter again on mtime row cycles to atime
        overlay.handle_action_nav(&Action::Accept);
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::atime);

        // Enter again on atime row cycles to none
        overlay.handle_action_nav(&Action::Accept);
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::none);
    }

    #[test]
    fn test_options_overlay_nav_hidemetadata_unhide_before_cycle() {
        GLOBAL::init_test_senders();
        STACK::init(FsView::new_nav(
            AbsPath::new("/tmp"),
            Visibility::DEFAULT,
            SortOrder::mtime,
        ));
        STORE::set(HideMetadata);

        let mut overlay = OptionsOverlay::default();
        let orders = overlay.sort_orders();
        overlay.view_lens = [0, orders.len(), 0, 0];
        // Position on 'mtime' row (index 1)
        overlay.cursor = [1, 1];

        // 1st press of Enter on mtime when HideMetadata is active unhides metadata and stays on mtime
        assert!(STORE::contains::<HideMetadata>());
        overlay.handle_action_nav(&Action::Accept);
        assert!(!STORE::contains::<HideMetadata>());
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::mtime);

        // 2nd press of Enter on mtime cycles to atime
        overlay.handle_action_nav(&Action::Accept);
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::atime);

        // 3rd press of Enter on atime cycles to none
        overlay.handle_action_nav(&Action::Accept);
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::none);

        // 4th press of Enter on none cycles to mtime
        overlay.handle_action_nav(&Action::Accept);
        assert_eq!(STACK::with_current(FsView::sort_order), SortOrder::mtime);
    }
}
