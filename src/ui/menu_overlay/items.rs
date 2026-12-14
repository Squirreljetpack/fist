use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use matchmaker::nucleo::{ColumnIndexable, Injector, WorkerInjector};
use ratatui::prelude::*;

use crate::{
    abspath::AbsPath,
    menu::{MenuActions, MenuEvaluationContext, MenuSnapshot, MenuStrategy},
    run::{
        action::FsAction,
        item::short_display,
        queue::QUEUE,
        state::{GLOBAL, MenuPrompt, TOAST, ToastStyle, lessfilter_cfg},
    },
};

use super::execute::extract_prompt_for;

/// Width reserved for a menu item label when sizing the menu to its content.
const MAX_ITEM_WIDTH: u16 = 10;

/// Maximum concurrent blocking workers evaluating configured menu action conditions.
const MENU_EVAL_WORKERS: usize = 8;

/// Built-in menu items whose condition/dispatch logic cannot be expressed as a
/// `MenuStrategy::Action` entry.
#[derive(Clone, PartialEq, Eq)]
pub enum StaticMenuItem {
    Extract,
    Unmount,
}

/// A menu item shown in the menu overlay.
#[derive(Clone, PartialEq, Eq)]
pub enum MenuItem {
    Static(StaticMenuItem),
    Configured {
        name: String,
        action: String,
        alias: Option<String>,
        is_action: bool,
    },
}

/// What running a [`StaticMenuItem`] asks the overlay to do.
#[derive(Debug)]
pub enum MenuOutcome {
    /// Open the input bar with this prompt; cancelling returns to the menu.
    Prompt(MenuPrompt),
    /// Nothing to show: a toast already reported the refusal.
    Stay,
    /// The work was dispatched or queued; close the menu.
    Close,
}

impl StaticMenuItem {
    /// Column 0: the item name.
    pub fn label(&self) -> &str {
        match self {
            StaticMenuItem::Extract => "extract",
            StaticMenuItem::Unmount => "unmount",
        }
    }

    /// Whether this static item applies to `snapshot`, returning an error
    /// message when a precondition no longer holds.
    pub(super) fn check(
        &self,
        snapshot: &MenuSnapshot,
    ) -> Result<(), &'static str> {
        match self {
            StaticMenuItem::Extract => {
                let supported = |p: &AbsPath| crate::unzip::supported(p.as_path());
                let all_selected_supported =
                    !snapshot.selected.is_empty() && snapshot.selected.iter().all(supported);
                let cursor_supported = snapshot.selected.is_empty()
                    && !snapshot.cursor_disabled
                    && snapshot.cursor.as_ref().is_some_and(supported);

                if all_selected_supported || cursor_supported {
                    Ok(())
                } else {
                    Err("Not a supported archive")
                }
            }
            StaticMenuItem::Unmount => {
                if snapshot
                    .target
                    .as_ref()
                    .is_some_and(|p| crate::mount::unmountable(p.as_path()).is_some())
                {
                    Ok(())
                } else {
                    Err("Not inside a mounted archive")
                }
            }
        }
    }

    /// Execute the static item on `path` / `targets`.
    pub fn action(
        &self,
        path: Option<AbsPath>,
        targets: Vec<AbsPath>,
        has_selection: bool,
        print_flavor: bool,
    ) -> MenuOutcome {
        match self {
            StaticMenuItem::Extract => {
                if print_flavor {
                    if targets.is_empty() {
                        return MenuOutcome::Stay;
                    }
                    TOAST::push(
                        ToastStyle::Normal,
                        "Queued extract",
                        targets.iter().map(|p| short_display(p, None)),
                    );
                    QUEUE::enqueue("extract".into(), targets);
                    MenuOutcome::Close
                } else if has_selection {
                    for target in targets {
                        QUEUE::start_extract(target, None);
                    }
                    MenuOutcome::Close
                } else if let Some(path) = path {
                    MenuOutcome::Prompt(extract_prompt_for(&path))
                } else {
                    MenuOutcome::Stay
                }
            }
            StaticMenuItem::Unmount => {
                let Some(path) = path else {
                    return MenuOutcome::Stay;
                };
                if let Some(mount_point) = crate::mount::unmountable(path.as_path()) {
                    GLOBAL::send_action(FsAction::Unmount(mount_point));
                    MenuOutcome::Close
                } else {
                    TOAST::notice(ToastStyle::Error, "Not inside a mounted archive");
                    MenuOutcome::Stay
                }
            }
        }
    }
}

impl MenuItem {
    /// Column 0: the item name.
    pub fn label(&self) -> &str {
        match self {
            MenuItem::Static(item) => item.label(),
            MenuItem::Configured { name, .. } => name,
        }
    }
}

/// A menu item paired with its configured alias and display rank.
#[derive(Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub item: MenuItem,
    pub alias: Option<String>,
    pub rank: usize,
}

impl MenuEntry {
    /// Column 0: the item name.
    pub fn label(&self) -> &str {
        self.item.label()
    }

    /// Column 0 display: the label with the alias hotkey letter capitalized
    /// and bold; when the letter does not occur in the label, it is
    /// appended as ` (X)`.
    pub fn hotkey_label(&self) -> Line<'static> {
        let label = self.label();
        let Some(letter) = self.alias.as_deref().and_then(|a| a.chars().next()) else {
            return Line::from(Span::raw(label.to_string()));
        };
        // Static items and Action entries get a bold white hotkey letter;
        // Lua/Queue entries get an italic-bold hotkey letter.
        let style = match &self.item {
            MenuItem::Configured {
                is_action: false, ..
            } => Style::default().add_modifier(Modifier::ITALIC | Modifier::BOLD),
            _ => Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        };

        match label
            .char_indices()
            .find(|(_, c)| c.eq_ignore_ascii_case(&letter))
        {
            Some((byte_idx, c)) => {
                let spans = vec![
                    Span::raw(label[..byte_idx].to_string()),
                    Span::styled(c.to_uppercase().collect::<String>(), style),
                    Span::raw(label[byte_idx + c.len_utf8()..].to_string()),
                ];
                Line::from(spans)
            }
            None => {
                let spans = vec![
                    Span::raw(format!("{label} (")),
                    Span::styled(letter.to_uppercase().collect::<String>(), style),
                    Span::raw(")"),
                ];
                Line::from(spans)
            }
        }
    }
}

impl ColumnIndexable for MenuEntry {
    fn get_str(
        &self,
        i: usize,
    ) -> std::borrow::Cow<'_, str> {
        match i {
            0 => self.label().into(),
            _ => String::new().into(),
        }
    }

    fn get_text(
        &self,
        i: usize,
    ) -> Text<'_> {
        match i {
            0 => Text::from(self.hotkey_label()),
            _ => Text::default(),
        }
    }
}

const STATIC_ITEMS: [StaticMenuItem; 2] = [StaticMenuItem::Extract, StaticMenuItem::Unmount];

/// Compute the inner content width needed to display all configured and static
/// menu items unconditionally, used when `MenuConfig::max_width == 0`.
pub(super) fn compute_max_width(
    actions: &MenuActions,
    column_spacing: u16,
) -> u16 {
    let statics = STATIC_ITEMS.into_iter().map(|item| MenuEntry {
        item: MenuItem::Static(item),
        alias: None,
        rank: 0,
    });
    let configured = actions.iter().map(|(key, action)| {
        let alias = action.alias.clone();
        MenuEntry {
            item: MenuItem::Configured {
                name: action.display_name(key),
                action: key.clone(),
                alias: alias.clone(),
                is_action: action.strategy == MenuStrategy::Action,
            },
            alias,
            rank: 0,
        }
    });
    let max_item_width = statics
        .chain(configured)
        .map(|entry| Text::from(entry.hotkey_label()).width() as u16)
        .max()
        .unwrap_or(MAX_ITEM_WIDTH)
        .max(MAX_ITEM_WIDTH);
    max_item_width + column_spacing
}

fn eval_configured_worker(
    actions: Arc<MenuActions>,
    ctx: Arc<MenuEvaluationContext<'static>>,
    cursor: Arc<AtomicUsize>,
    injector: WorkerInjector<MenuEntry, ()>,
) {
    loop {
        if injector.is_closed() {
            return;
        }
        let idx = cursor.fetch_add(1, Ordering::Relaxed);
        let Some((key, action)) = actions.get_index(idx) else {
            return;
        };
        if !ctx.is_applicable(action) {
            continue;
        }
        let alias = action.alias.clone();
        let item = MenuItem::Configured {
            name: action.display_name(key),
            action: key.clone(),
            alias: alias.clone(),
            is_action: action.strategy == MenuStrategy::Action,
        };
        if injector
            .push(MenuEntry {
                item,
                alias,
                rank: idx,
            })
            .is_err()
        {
            return;
        }
    }
}

/// Evaluate configured and static menu items against `snapshot` off the render
/// thread, streaming passing entries directly into `injector` (configured
/// actions first, static items last). Exits early once the owning worker is
/// restarted or dropped.
pub(super) fn stream_menu_items(
    snapshot: MenuSnapshot,
    actions: Arc<MenuActions>,
    injector: WorkerInjector<MenuEntry, ()>,
) {
    if injector.is_closed() {
        return;
    }

    let lcfg = lessfilter_cfg();
    let ctx = Arc::new(MenuEvaluationContext::from_snapshot(snapshot, lcfg));

    if !actions.is_empty() {
        let cursor = Arc::new(AtomicUsize::new(0));
        let worker_count = actions.len().min(MENU_EVAL_WORKERS);

        // Clone every sibling injector before running on this thread so nucleo's
        // active_injectors count cannot hit zero while helpers are still live.
        for _ in 1..worker_count {
            let actions = Arc::clone(&actions);
            let ctx = Arc::clone(&ctx);
            let cursor = Arc::clone(&cursor);
            let injector = injector.clone();
            tokio::task::spawn_blocking(move || {
                eval_configured_worker(actions, ctx, cursor, injector);
            });
        }
        eval_configured_worker(
            Arc::clone(&actions),
            Arc::clone(&ctx),
            cursor,
            injector.clone(),
        );
    }

    let static_base = actions.len();
    for (idx, item) in STATIC_ITEMS.into_iter().enumerate() {
        if injector.is_closed() {
            return;
        }
        if item.check(&ctx.snapshot).is_ok()
            && injector
                .push(MenuEntry {
                    item: MenuItem::Static(item),
                    alias: None,
                    rank: static_base + idx,
                })
                .is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn extract_action_starts_for_selections_queues_on_print_and_prompts_for_cursor() {
        // Mutates the process-global queue, so serialize with the other writers.
        let _guard = crate::run::queue::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        GLOBAL::init_test_senders();
        let dir = tempfile::tempdir().unwrap();
        let a = AbsPath::new_unchecked(dir.path().join("first.tar.gz"));
        let b = AbsPath::new_unchecked(dir.path().join("second.zip"));

        let prompt_outcome =
            StaticMenuItem::Extract.action(Some(a.clone()), vec![a.clone()], false, false);
        assert!(matches!(prompt_outcome, MenuOutcome::Prompt(_)));

        // Alt-Enter (print_flavor = true) queues pending rows without prompting
        let queued_outcome =
            StaticMenuItem::Extract.action(Some(a.clone()), vec![a.clone(), b.clone()], true, true);
        assert!(matches!(queued_outcome, MenuOutcome::Close));
        {
            let mut state = crate::run::queue::QUEUE_STATE.lock().unwrap();
            let queued: Vec<_> = state
                .shared
                .iter()
                .filter(|i| {
                    i.kind == "extract"
                        && (i.src == vec![a.clone()] || i.src == vec![b.clone()])
                        && i.status.state.is_pending()
                })
                .collect();
            assert_eq!(queued.len(), 2);
            state.shared.retain(|i| {
                !(i.kind == "extract" && (i.src == vec![a.clone()] || i.src == vec![b.clone()]))
            });
        }

        // Normal accept with selections starts extraction rows immediately
        let started_outcome = StaticMenuItem::Extract.action(
            Some(a.clone()),
            vec![a.clone(), b.clone()],
            true,
            false,
        );
        assert!(matches!(started_outcome, MenuOutcome::Close));
        {
            let mut state = crate::run::queue::QUEUE_STATE.lock().unwrap();
            let started: Vec<_> = state
                .shared
                .iter()
                .filter(|i| {
                    i.kind == "extract"
                        && (i.src == vec![a.clone()] || i.src == vec![b.clone()])
                        && !i.status.state.is_pending()
                })
                .collect();
            assert_eq!(started.len(), 2);
            state.shared.retain(|i| {
                !(i.kind == "extract" && (i.src == vec![a.clone()] || i.src == vec![b.clone()]))
            });
        }
    }
}
