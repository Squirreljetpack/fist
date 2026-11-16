//! Per-row option specs for queue items.
//!
//! An option is a named, single-valued setting attached to one [`QueueItem`]
//! ([`QueueItem::options`](super::QueueItem)). The UI edits the effective
//! value (the row's override, or the spec default); the dispatcher parses the
//! overrides back into engine parameters. Builtin specs are declared here;
//! custom menu actions declare their own via [`crate::menu::MenuAction::options`].

use cba::vecmap::VecMap;
use fist_copy::{ConflictStrategy, RootStrategy, TransferDefaults, TransferParams};

/// How an option's value is chosen in the UI.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OptionKind {
    /// A fixed set of values, cycled in place. With fewer than two choices
    /// the option is typed instead, and a lone choice is a placeholder.
    Choice {
        #[serde(default)]
        choices: Vec<String>,
    },
}

impl OptionKind {
    /// The selectable values, in cycle order. Fewer than two means the
    /// option is typed (see [`crate::ui::item_options_overlay`]).
    pub fn choices(&self) -> &[String] {
        match self {
            Self::Choice { choices } => choices,
        }
    }
}

/// One configurable option of a queue row.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OptionSpec {
    /// Stable identifier: the key in the row's override map and in the lua
    /// `options` table.
    pub key: String,
    /// Menu row text.
    pub label: String,
    #[serde(flatten)]
    pub kind: OptionKind,
    /// Effective value when the row has no override.
    #[serde(default)]
    pub default: String,
    /// One-line explanation shown while the option is focused.
    #[serde(default)]
    pub help: String,
}

/// Whether `kind` has any configurable per-row options.
pub fn has_specs(kind: &str) -> bool {
    matches!(kind, "copy" | "move")
        || crate::run::state::MENU_ACTIONS
            .get()
            .and_then(|actions| actions.get(kind))
            .is_some_and(|action| !action.options.is_empty())
}

/// Option specs for `kind`: builtin strategies for `copy`/`move`, or the
/// custom menu action's configured `options`.
pub fn specs_for(kind: &str) -> Vec<OptionSpec> {
    if matches!(kind, "copy" | "move") {
        return builtin_specs(kind);
    }
    crate::run::state::MENU_ACTIONS
        .get()
        .and_then(|actions| actions.get(kind))
        .map(|action| action.options.clone())
        .unwrap_or_default()
}

/// The builtin option specs for a queue kind: transfers (`copy`/`move`) get
/// the conflict and root strategies; every other kind has none.
pub fn builtin_specs(kind: &str) -> Vec<OptionSpec> {
    if !matches!(kind, "copy" | "move") {
        return Vec::new();
    }
    let engine = TransferParams::default();
    vec![
        OptionSpec {
            key: "conflict".into(),
            label: "On conflict".into(),
            kind: OptionKind::Choice {
                choices: ["fail", "overwrite", "skip", "rename-suffix", "abort"]
                    .map(String::from)
                    .to_vec(),
            },
            default: conflict_spelling(engine.conflict).into(),
            help: "What to do with an entry that already exists inside the tree".into(),
        },
        OptionSpec {
            key: "merge".into(),
            label: "If target exists".into(),
            kind: OptionKind::Choice {
                choices: ["overwrite", "merge", "rename", "fail"]
                    .map(String::from)
                    .to_vec(),
            },
            default: root_spelling(engine.root).into(),
            help: "What to do when the destination itself already exists".into(),
        },
    ]
}

/// Build a [`TransferParams`] from config `defaults`, the transfer direction
/// (`is_move`), and per-row option overrides in `opts`. Unset keys keep
/// engine defaults; unknown keys and values are logged and ignored.
pub fn transfer_params(
    defaults: &TransferDefaults,
    is_move: bool,
    opts: &VecMap<String, String>,
) -> TransferParams {
    let mut params = TransferParams::from_defaults(defaults, is_move);
    for (key, value) in opts.iter() {
        match key.as_str() {
            "conflict" => match parse_conflict(value) {
                Some(c) => params.conflict = c,
                None => log::warn!("Unknown conflict option: {value:?}"),
            },
            "merge" => match parse_root(value) {
                Some(r) => params.root = r,
                None => log::warn!("Unknown merge option: {value:?}"),
            },
            _ => log::warn!("Unknown transfer option: {key:?}"),
        }
    }
    params
}

/// The user-facing spelling of a [`ConflictStrategy`].
pub fn conflict_spelling(c: ConflictStrategy) -> &'static str {
    match c {
        ConflictStrategy::Fail => "fail",
        ConflictStrategy::Overwrite => "overwrite",
        ConflictStrategy::Skip => "skip",
        ConflictStrategy::RenameSuffix => "rename-suffix",
        ConflictStrategy::Abort => "abort",
    }
}

/// Parse a user-facing [`ConflictStrategy`] spelling.
pub fn parse_conflict(s: &str) -> Option<ConflictStrategy> {
    Some(match s {
        "fail" => ConflictStrategy::Fail,
        "overwrite" => ConflictStrategy::Overwrite,
        "skip" => ConflictStrategy::Skip,
        "rename-suffix" => ConflictStrategy::RenameSuffix,
        "abort" => ConflictStrategy::Abort,
        _ => return None,
    })
}

/// The user-facing spelling of a [`RootStrategy`].
pub fn root_spelling(r: RootStrategy) -> &'static str {
    match r {
        RootStrategy::Overwrite => "overwrite",
        RootStrategy::Merge => "merge",
        RootStrategy::Rename => "rename",
        RootStrategy::Fail => "fail",
    }
}

/// Parse a user-facing [`RootStrategy`] spelling.
pub fn parse_root(s: &str) -> Option<RootStrategy> {
    Some(match s {
        "overwrite" => RootStrategy::Overwrite,
        "merge" => RootStrategy::Merge,
        "rename" => RootStrategy::Rename,
        "fail" => RootStrategy::Fail,
        _ => return None,
    })
}
