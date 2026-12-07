//! Menu condition model: rules, scopes, alternatives and evaluation.

use std::collections::HashMap;

use serde::{Deserialize, Deserializer, Serialize as _, Serializer, ser::SerializeSeq};

use crate::{
    abspath::AbsPath,
    lessfilter::{
        Categories, LessfilterSettings,
        file_rule::{FileData, FileRule, FileRuleKind},
        rule_matcher::Test,
    },
};

/// Read a `condition` field: a lone condition, or `{ any = [ ... ] }`
/// alternatives.
pub fn deserialize_conditions<'de, D>(deserializer: D) -> Result<Vec<MenuCondition>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Any {
        any: Vec<MenuCondition>,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Helper {
        Any(Any),
        One(MenuCondition),
    }

    Ok(match Helper::deserialize(deserializer)? {
        Helper::Any(any) if any.any.is_empty() => {
            return Err(serde::de::Error::custom(
                "an `any` condition needs at least one alternative",
            ));
        }
        Helper::Any(any) => any.any,
        Helper::One(one) => vec![one],
    })
}

/// Write a `condition` back in the shape [`deserialize_conditions`] reads.
pub fn serialize_conditions<S>(
    conditions: &[MenuCondition],
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    #[derive(serde::Serialize)]
    struct Any<'a> {
        any: &'a [MenuCondition],
    }

    match conditions {
        [] => serializer.serialize_seq(Some(0))?.end(),
        [one] => one.serialize(serializer),
        many => Any { any: many }.serialize(serializer),
    }
}

/// Repetition of a rule set, scoped by [`SelectedCondition`].
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct RepeatCondition {
    /// Which state the rule set is evaluated against.
    #[serde(default)]
    pub selected: SelectedCondition,
    /// The rules every target must satisfy; defaults to `*` (any target).
    #[serde(default = "default_rules")]
    pub condition: RuleSet,
    #[serde(default)]
    pub strict: bool,
    /// Optional Lua predicate evaluated once with all resolved `paths`, only
    /// after `condition` passes on every target. Truthy return = pass; empty = no gate.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lua_gate: String,
}

/// The rule set a [`RepeatCondition`] falls back to when it omits one.
fn default_rules() -> RuleSet {
    RuleSet(vec!["*".parse().expect("`*` is a valid file rule")])
}

/// One or more [`FileRule`]s that must all pass: a set passes iff every rule in
/// it passes, so a single rule and a one-element set are equivalent. Written as
/// a bare rule string or as an array of them.
#[derive(Debug, Clone)]
pub struct RuleSet(Vec<FileRule>);

impl RuleSet {
    pub fn rules(&self) -> &[FileRule] {
        &self.0
    }

    /// Whether every rule in the set passes.
    fn passes(
        &self,
        rule_passes: impl FnMut(&FileRule) -> bool,
    ) -> bool {
        self.0.iter().all(rule_passes)
    }

    /// Whether one of the rules requires a program that is not installed, so
    /// the set can never pass.
    fn fails_has(&self) -> bool {
        self.0.iter().any(rule_fails_has)
    }
}

impl From<FileRule> for RuleSet {
    fn from(rule: FileRule) -> Self {
        Self(vec![rule])
    }
}

impl From<Vec<FileRule>> for RuleSet {
    fn from(rules: Vec<FileRule>) -> Self {
        Self(rules)
    }
}

impl<'de> serde::Deserialize<'de> for RuleSet {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        cba::bird::one_or_many::deserialize(deserializer).map(Self)
    }
}

impl serde::Serialize for RuleSet {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        cba::bird::one_or_many::serialize(&self.0, serializer)
    }
}

/// Whether a single rule requires a program that is not on `PATH`.
fn rule_fails_has(rule: &FileRule) -> bool {
    !rule.invert && matches!(&rule.kind, FileRuleKind::Have(program) if !cba::broc::has(program))
}

/// A criterion evaluated against the picker state at menu open.
/// The action is visible iff at least one of the conditions is satisfied;
/// none of them = always visible.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(untagged)]
pub enum MenuCondition {
    /// Positional: exactly as many items must be selected as there are sets,
    /// and set *i* must match the *i*-th selected item in selection order.
    Seq(Vec<RuleSet>),
    /// Repetition of a rule set, scoped by [`SelectedCondition`].
    Repeat(RepeatCondition),
}

impl MenuCondition {
    /// Whether the condition can never pass because it requires a program that
    /// is not installed.
    pub(super) fn fails_has(&self) -> bool {
        match self {
            // every position must pass, so one bad position kills the seq
            MenuCondition::Seq(sets) => sets.iter().any(RuleSet::fails_has),
            // the rules of one repeat are all required at once
            MenuCondition::Repeat(repeat) => repeat.condition.fails_has(),
        }
    }
}

/// The picker state a [`MenuCondition::Repeat`] rule is evaluated against.
///
/// Serialized as the lowercase variant name, or as a bare usize for
/// [`SelectedCondition::Selections`] (`selected = 2`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SelectedCondition {
    /// The current results row item. Requires an enabled cursor with an item;
    /// strict additionally requires that nothing is selected. The rule is
    /// evaluated against the cursor item.
    #[default]
    Cursor,
    /// The current directory. Non-strict requires the Nav view directory,
    /// regardless of the cursor; strict requires a current directory while
    /// the cursor is disabled (the prompt state). The rule is evaluated
    /// against that directory.
    Cwd,
    /// The selected items: strict requires exactly *n*, non-strict at least
    /// *n*. The rule must match every selected item.
    Selections(usize),
    /// One active target: the selected items when any are selected (any amount),
    /// the cursor item otherwise, falling back to the current directory while the
    /// cursor is disabled; fails when none of these resolve. Strict requires
    /// the resolved target set to contain exactly one path. The rule must
    /// match every path in the target set.
    Active,
}

impl serde::Serialize for SelectedCondition {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match self {
            SelectedCondition::Cursor => serializer.serialize_str("cursor"),
            SelectedCondition::Cwd => serializer.serialize_str("cwd"),
            SelectedCondition::Selections(n) => serializer.serialize_u64(*n as u64),
            SelectedCondition::Active => serializer.serialize_str("active"),
        }
    }
}

impl<'de> Deserialize<'de> for SelectedCondition {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = SelectedCondition;

            fn expecting(
                &self,
                formatter: &mut std::fmt::Formatter,
            ) -> std::fmt::Result {
                formatter.write_str("a non-negative integer or \"cursor\", \"cwd\", \"active\"")
            }

            fn visit_u64<E: serde::de::Error>(
                self,
                v: u64,
            ) -> Result<Self::Value, E> {
                Ok(SelectedCondition::Selections(v as usize))
            }

            fn visit_i64<E: serde::de::Error>(
                self,
                v: i64,
            ) -> Result<Self::Value, E> {
                if v < 0 {
                    Err(E::custom("selections count must be non-negative"))
                } else {
                    Ok(SelectedCondition::Selections(v as usize))
                }
            }

            fn visit_str<E: serde::de::Error>(
                self,
                v: &str,
            ) -> Result<Self::Value, E> {
                match v {
                    "cursor" => Ok(SelectedCondition::Cursor),
                    "cwd" => Ok(SelectedCondition::Cwd),
                    "active" | "single" => Ok(SelectedCondition::Active),
                    other => Err(E::unknown_variant(other, &["cursor", "cwd", "active"])),
                }
            }

            fn visit_string<E: serde::de::Error>(
                self,
                v: String,
            ) -> Result<Self::Value, E> {
                self.visit_str(&v)
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// Whether the action is applicable against the state at menu open.
/// `cache` holds the [`FileData`] computed per file so each file's data is
/// built at most once per menu open.
pub fn condition_passes<'a>(
    conditions: &[MenuCondition],
    selected: &[AbsPath],
    cursor: Option<&AbsPath>,
    cursor_disabled: bool,
    cwd: Option<&AbsPath>,
    nav_cwd: Option<&AbsPath>,
    cache: &HashMap<AbsPath, FileData<'a>>,
    settings: &LessfilterSettings,
    categories: &'a Categories,
) -> bool {
    conditions.is_empty()
        || conditions.iter().any(|c| {
            c.passes(
                selected,
                cursor,
                cursor_disabled,
                cwd,
                nav_cwd,
                cache,
                settings,
                categories,
            )
        })
}

fn with_data<'a>(
    cache: &HashMap<AbsPath, FileData<'a>>,
    settings: &LessfilterSettings,
    categories: &'a Categories,
    path: &AbsPath,
    f: impl FnOnce(&FileData<'a>) -> bool,
) -> bool {
    match cache.get(path) {
        Some(data) => f(data),
        None => f(&FileData::new(path.clone(), settings, categories)),
    }
}

impl MenuCondition {
    fn passes<'a>(
        &self,
        selected: &[AbsPath],
        cursor: Option<&AbsPath>,
        cursor_disabled: bool,
        cwd: Option<&AbsPath>,
        nav_cwd: Option<&AbsPath>,
        cache: &HashMap<AbsPath, FileData<'a>>,
        settings: &LessfilterSettings,
        categories: &'a Categories,
    ) -> bool {
        let passes_rules = |path: &AbsPath, rules: &RuleSet| {
            rules.passes(|rule| {
                with_data(cache, settings, categories, path, |d| rule.passes(path, d))
            })
        };
        match self {
            MenuCondition::Seq(sets) => {
                selected.len() == sets.len()
                    && selected
                        .iter()
                        .zip(sets)
                        .all(|(path, rules)| passes_rules(path, rules))
            }
            MenuCondition::Repeat(RepeatCondition {
                selected: which,
                condition,
                strict,
                lua_gate,
            }) => {
                let targets: Vec<&AbsPath> = match which {
                    SelectedCondition::Cursor => {
                        if cursor_disabled || (*strict && !selected.is_empty()) {
                            return false;
                        }
                        match cursor {
                            Some(cursor) => vec![cursor],
                            None => return false,
                        }
                    }
                    SelectedCondition::Cwd => {
                        if *strict {
                            if cursor_disabled {
                                match cwd {
                                    Some(cwd) => vec![cwd],
                                    None => return false,
                                }
                            } else {
                                return false;
                            }
                        } else {
                            match nav_cwd {
                                Some(nav) => vec![nav],
                                None => return false,
                            }
                        }
                    }
                    SelectedCondition::Selections(n) => {
                        if (*strict && selected.len() != *n) || (!*strict && selected.len() < *n) {
                            return false;
                        }
                        selected.iter().collect()
                    }
                    SelectedCondition::Active => {
                        // resolve the target set: selections → cursor → cwd
                        let targets: Vec<&AbsPath> = if !selected.is_empty() {
                            selected.iter().collect()
                        } else if !cursor_disabled {
                            match cursor {
                                Some(cursor) => vec![cursor],
                                None => return false,
                            }
                        } else {
                            match cwd {
                                Some(cwd) => vec![cwd],
                                None => return false,
                            }
                        };
                        if *strict && targets.len() != 1 {
                            return false;
                        }
                        targets
                    }
                };
                if !targets.iter().all(|path| passes_rules(path, condition)) {
                    return false;
                }
                if lua_gate.is_empty() {
                    true
                } else {
                    match crate::lua::eval_gate(lua_gate, &targets) {
                        Ok(passed) => passed,
                        Err(e) => {
                            log::warn!("lua_gate failed: {e}");
                            false
                        }
                    }
                }
            }
        }
    }
}
