//! Menu actions and condition evaluation for custom actions.

mod condition;
mod load;
pub mod plugins;

pub use condition::{
    MenuCondition, RepeatCondition, RuleSet, SelectedCondition, condition_passes,
    deserialize_conditions, serialize_conditions,
};
pub use load::BUNDLED_ACTIONS;

use std::collections::HashMap;

use crate::{
    abspath::AbsPath,
    aliases::RenderCtx,
    lessfilter::{Categories, LessfilterConfig, LessfilterSettings, file_rule::FileData},
    run::{item::PathItem, queue::options::OptionSpec, register::resolve_target, state::STACK},
};
use cba::define_collection_wrapper;
use indexmap::IndexMap;
use matchmaker::render::MMState;

define_collection_wrapper!(
    /// Custom actions, keyed by name. Insertion order is the menu display order.
    #[derive(Debug, Clone, serde::Serialize)]
    #[serde(transparent)]
    MenuActions: IndexMap<String, MenuAction>
);

impl Default for MenuActions {
    fn default() -> Self {
        Self::new()
    }
}

/// Sentinel `prefix` replaced with the stem of the declaring file at load
/// time; an empty prefix drops the prefix from the menu row entirely.
pub const DEFAULT_PREFIX: &str = ":";

fn default_prefix() -> String {
    DEFAULT_PREFIX.to_string()
}

/// Outcome of resolving a menu action name (canonical or bare).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionResolveError<'a> {
    NotFound,
    Ambiguous(Vec<&'a str>),
}

impl MenuActions {
    /// Resolve an action by canonical key (`prefix: key`) or by bare key when
    /// unambiguous.
    pub fn resolve<'a>(
        &'a self,
        name: &str,
    ) -> Result<(&'a str, &'a MenuAction), ActionResolveError<'a>> {
        if let Some((k, a)) = self.inner.get_key_value(name) {
            return Ok((k.as_str(), a));
        }
        let mut matches = self.inner.iter().filter(|(k, a)| a.bare_name(k) == name);
        match (matches.next(), matches.next()) {
            (Some((k, a)), None) => Ok((k.as_str(), a)),
            (Some((k1, _)), Some((k2, _))) => {
                let mut names = vec![k1.as_str(), k2.as_str()];
                names.extend(matches.map(|(k, _)| k.as_str()));
                Err(ActionResolveError::Ambiguous(names))
            }
            (None, _) => Err(ActionResolveError::NotFound),
        }
    }

    /// Bare key without prefix when no other loaded action shares that bare
    /// name, otherwise the full canonical key.
    pub fn short_name<'a>(
        &'a self,
        key: &'a str,
    ) -> &'a str {
        let Some(action) = self.inner.get(key) else {
            return key;
        };
        let bare = action.bare_name(key);
        let count = self
            .inner
            .iter()
            .filter(|(k, a)| a.bare_name(k) == bare)
            .take(2)
            .count();
        if count == 1 { bare } else { key }
    }
}

/// A menu action is activated through [`crate::ui::menu_overlay::MenuOverlay`]
/// and runs a lua script or dispatches a bindable action on the focused items.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct MenuAction {
    /// The action is visible in the menu iff at least one alternative passes;
    /// pure alternatives are written `{ any = [ ... ] }`, while a lone
    /// condition needs no wrapper. An empty list means always visible.
    #[serde(
        default,
        deserialize_with = "deserialize_conditions",
        serialize_with = "serialize_conditions"
    )]
    pub condition: Vec<MenuCondition>,
    /// Lua script executed for this action (`@file` syntax supported).
    pub command: String,
    /// Menu group label: the row reads `{prefix}: {key}`. The default `:`
    /// resolves to the stem of the file declaring the action, and `""`
    /// drops the prefix from the row.
    #[serde(default = "default_prefix")]
    pub prefix: String,
    /// Alias shown in the second column of the menu (e.g. `w`).
    #[serde(default)]
    pub alias: Option<String>,
    /// Free-form description of the action, shown in the menu help's Action
    /// Guidance section when the action is listed.
    #[serde(default)]
    pub help: String,
    #[serde(default)]
    pub strategy: MenuStrategy,
    /// Whether queued executions of this action require a non-empty
    /// destination: `All` silently skips such a row when its destination is
    /// empty, an exact selector reports an error.
    #[serde(default)]
    pub requires_dest: bool,
    /// Overrides the strategy's default closing behavior: `Some(true)` always
    /// closes the menu after the action is chosen, `Some(false)` keeps it
    /// open, `None` follows the strategy default.
    #[serde(default)]
    pub close: Option<bool>,
    /// Options this action wants its item menu to show. Empty for actions
    /// without options (and for all builtins).
    #[serde(default)]
    pub options: Vec<OptionSpec>,
}

impl MenuAction {
    /// The row label: `{prefix}: {key}`, or just `{key}` when the prefix is
    /// empty or already present on `key`.
    pub fn display_name(
        &self,
        key: &str,
    ) -> String {
        if self.prefix.is_empty() || self.prefix == DEFAULT_PREFIX {
            key.to_string()
        } else if key
            .strip_prefix(&self.prefix)
            .is_some_and(|rest| rest.starts_with(": "))
        {
            key.to_string()
        } else {
            format!("{}: {key}", self.prefix)
        }
    }

    /// The action name without its `{prefix}: ` leader.
    pub fn bare_name<'a>(
        &self,
        key: &'a str,
    ) -> &'a str {
        if self.prefix.is_empty() || self.prefix == DEFAULT_PREFIX {
            key
        } else {
            key.strip_prefix(&self.prefix)
                .and_then(|rest| rest.strip_prefix(": "))
                .unwrap_or(key)
        }
    }

    /// Remove the alternatives whose host rules fail on this host, since they
    /// can never pass. Returns whether anything is left to show: an action
    /// whose every alternative is gone is invisible for good.
    fn retain_possible_alternatives(&mut self) -> bool {
        // no conditions at all means always visible
        if self.condition.is_empty() {
            return true;
        }
        self.condition.retain(|condition| !condition.fails_here());
        !self.condition.is_empty()
    }

    /// Whether choosing this action closes the menu: `close` overrides the
    /// strategy default (`Action`/Exec*/Enqueue close, Queue/QueueBatch keep open).
    pub fn closes(&self) -> bool {
        self.close.unwrap_or(matches!(
            self.strategy,
            MenuStrategy::Action
                | MenuStrategy::Exec
                | MenuStrategy::ExecWait
                | MenuStrategy::ExecSilent
                | MenuStrategy::ExecPaged
                | MenuStrategy::Enqueue
        ))
    }

    /// Parse [`Self::command`] as a bindable action (`FsAction` or matchmaker `Action`).
    pub fn parse_action(&self) -> Result<matchmaker::action::Action<crate::run::FsAction>, String> {
        self.command.parse()
    }

    /// Pure target resolution according to action condition variants.
    pub fn resolve_targets(
        &self,
        selected: Vec<AbsPath>,
        fallback_target: Option<AbsPath>,
        cursor_disabled: bool,
        cwd: Option<AbsPath>,
        nav_cwd: Option<AbsPath>,
    ) -> Vec<AbsPath> {
        if cursor_disabled
            && self.condition.iter().any(|c| {
                matches!(
                    c,
                    MenuCondition::Repeat(RepeatCondition {
                        selected: SelectedCondition::Cwd,
                        strict: true,
                        ..
                    })
                )
            })
        {
            cwd.or(fallback_target).into_iter().collect()
        } else if self.condition.iter().any(|c| {
            matches!(
                c,
                MenuCondition::Repeat(RepeatCondition {
                    selected: SelectedCondition::Cwd,
                    strict: false,
                    ..
                })
            )
        }) {
            nav_cwd.or(fallback_target).into_iter().collect()
        } else if self.condition.iter().any(|c| {
            matches!(
                c,
                MenuCondition::Repeat(RepeatCondition {
                    selected: SelectedCondition::Active,
                    ..
                })
            )
        }) && selected.is_empty()
            && cursor_disabled
        {
            cwd.or(fallback_target).into_iter().collect()
        } else if selected.is_empty() {
            fallback_target.into_iter().collect()
        } else {
            selected
        }
    }
}

/// How a menu action runs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MenuStrategy {
    /// Dispatch a bindable [`crate::run::FsAction`] or [`matchmaker::action::Action`].
    Action,
    /// Run the action's command through the lua engine and wait for it.
    #[serde(alias = "Execute")]
    Exec,
    /// Run the action's command through the lua engine, wait for it, and then prompt for Enter.
    #[serde(alias = "ExecuteWait")]
    ExecWait,
    /// Run the action's command through the lua engine in the background.
    #[default]
    #[serde(alias = "ExecuteSilent")]
    ExecSilent,
    /// Run the action's command through the lua engine, wait for it, and page
    /// its stdout.
    #[serde(alias = "ExecutePaged")]
    ExecPaged,
    /// Enqueue all target items into a single queue item and keep the menu open.
    Queue,
    /// Enqueue the target items into queue items of at most `n` paths each and
    /// keep the menu open.
    QueueBatch(usize),
    /// Enqueue all target items into a single queue item and start it right
    /// away.
    Enqueue,
}

/// Thread-safe snapshot of the picker and stack state needed to evaluate
/// menu action conditions and builtins off the render thread.
#[derive(Debug, Clone)]
pub struct MenuSnapshot {
    pub selected: Vec<AbsPath>,
    pub cursor: Option<AbsPath>,
    pub cursor_disabled: bool,
    pub cwd: Option<AbsPath>,
    pub nav_cwd: Option<AbsPath>,
    /// The action target: the cursor row, or the cwd while the cursor is
    /// disabled (prompt focus); `None` when there is nothing to act on (an
    /// empty listing outside the cwd prompt).
    pub target: Option<AbsPath>,
}

impl MenuSnapshot {
    pub fn capture(state: &MMState<'_, PathItem, RenderCtx>) -> Self {
        let selected = state.map_selections_to_vec(|_, item| item.path.clone());
        let cursor_disabled = state.picker_ui.results.cursor_disabled();
        let cursor = if cursor_disabled {
            None
        } else {
            state.current_raw().map(|item| item.path.clone())
        };
        let cwd = STACK::cwd();
        let nav_cwd = STACK::nav_cwd();
        let target = resolve_target(state, true);
        Self {
            selected,
            cursor,
            cursor_disabled,
            cwd,
            nav_cwd,
            target,
        }
    }
}

pub struct MenuEvaluationContext<'a> {
    pub snapshot: MenuSnapshot,
    pub cache: HashMap<AbsPath, FileData<'a>>,
    pub settings: &'a LessfilterSettings,
    pub categories: &'a Categories,
}

impl<'a> MenuEvaluationContext<'a> {
    pub fn new(
        state: &MMState<'_, PathItem, RenderCtx>,
        lcfg: &'a LessfilterConfig,
    ) -> Self {
        Self::from_snapshot(MenuSnapshot::capture(state), lcfg)
    }

    pub fn from_snapshot(
        snapshot: MenuSnapshot,
        lcfg: &'a LessfilterConfig,
    ) -> Self {
        let mut cache = HashMap::new();
        for path in snapshot
            .selected
            .iter()
            .chain(snapshot.cursor.iter())
            .chain(snapshot.cwd.iter())
            .chain(snapshot.nav_cwd.iter())
        {
            cache
                .entry(path.clone())
                .or_insert_with(|| FileData::new(path.clone(), &lcfg.settings, &lcfg.categories));
        }
        Self {
            snapshot,
            cache,
            settings: &lcfg.settings,
            categories: &lcfg.categories,
        }
    }

    pub fn is_applicable(
        &self,
        action: &MenuAction,
    ) -> bool {
        condition_passes(
            &action.condition,
            &self.snapshot.selected,
            self.snapshot.cursor.as_ref(),
            self.snapshot.cursor_disabled,
            self.snapshot.cwd.as_ref(),
            self.snapshot.nav_cwd.as_ref(),
            &self.cache,
            self.settings,
            self.categories,
        )
    }

    pub fn resolve_targets(
        &self,
        action: &MenuAction,
    ) -> Vec<AbsPath> {
        action.resolve_targets(
            self.snapshot.selected.clone(),
            self.snapshot.target.clone(),
            self.snapshot.cursor_disabled,
            self.snapshot.cwd.clone(),
            self.snapshot.nav_cwd.clone(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixed_keys_coexist_and_resolve_unambiguously() {
        let temp_dir = std::env::temp_dir().join("fist_test_prefixed_coexist");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("diff.toml"),
            "[diff]\nprefix = \"\"\ncommand = \"print('file')\"\n",
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("git.toml"),
            "[diff]\ncommand = \"print('git')\"\n\n[status]\ncommand = \"print('st')\"\n",
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("a.toml"),
            "[shared]\ncommand = \"print('a')\"\n",
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("b.toml"),
            "[shared]\ncommand = \"print('b')\"\n",
        )
        .unwrap();

        let (actions, errors) =
            MenuActions::load_all(&temp_dir.join("primary.toml"), &temp_dir, true);
        assert!(errors.is_empty(), "unexpected load errors: {errors:?}");

        assert_eq!(actions.resolve("diff").unwrap().0, "diff");
        assert_eq!(actions.resolve("git: diff").unwrap().0, "git: diff");
        assert_eq!(actions.resolve("status").unwrap().0, "git: status");
        assert_eq!(actions.resolve("git: status").unwrap().0, "git: status");
        assert!(matches!(
            actions.resolve("shared"),
            Err(ActionResolveError::Ambiguous(ref m)) if m.len() == 2
        ));

        assert_eq!(actions.short_name("git: status"), "status");
        assert_eq!(actions.short_name("git: diff"), "git: diff");
        assert_eq!(actions.short_name("diff"), "diff");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
