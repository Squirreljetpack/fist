//! Loading menu actions from the primary file and the actions folder.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};

use crate::menu::{DEFAULT_PREFIX, MenuAction, MenuActions, MenuStrategy};

/// Bundled default `actions.toml` used when the user's primary actions file
/// is missing on disk.
pub const BUNDLED_ACTIONS: &str = include_str!("../../assets/config/actions.toml");

/// Menu action keys reserved for the builtin queue kinds and the queue
/// selectors; defining a non-`Action` menu action under one of these
/// (case-insensitively) or any menu action under the empty key is a config error.
pub const RESERVED_KEYS: [&str; 10] = [
    "copy", "move", "symlink", "none", "all", "builtins", "first", "last", "default", "",
];

impl<'de> Deserialize<'de> for MenuActions {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let map = IndexMap::<String, MenuAction>::deserialize(deserializer)?;
        for (key, action) in &map {
            check_definition(key, action).map_err(serde::de::Error::custom)?;
        }
        Ok(Self::new_from(map))
    }
}

/// Reject invalid keys, invalid `Action` commands/fields, or queue-strategy conflicts.
fn check_definition(
    key: &str,
    action: &MenuAction,
) -> Result<(), String> {
    if key.is_empty() {
        return Err(format!("menu action key {key:?} cannot be empty"));
    }
    if action.strategy == MenuStrategy::Action {
        action.parse_action().map_err(|e| {
            format!(
                "menu action {key:?} has invalid command {:?}: {e}",
                action.command
            )
        })?;
        if action.requires_dest {
            return Err(format!(
                "menu action {key:?} cannot set `requires_dest = true` with `strategy = \"Action\"`"
            ));
        }
        if !action.options.is_empty() {
            return Err(format!(
                "menu action {key:?} cannot define `options` with `strategy = \"Action\"`"
            ));
        }
        if action.close == Some(false) {
            return Err(format!(
                "menu action {key:?} cannot set `close = false` with `strategy = \"Action\"`"
            ));
        }
        return Ok(());
    }
    if RESERVED_KEYS.iter().any(|r| key.eq_ignore_ascii_case(r)) {
        return Err(format!("menu action key {key:?} is reserved"));
    }
    // an enqueued row starts right away, so nothing can supply the
    // destination `requires_dest` waits for
    if action.strategy == MenuStrategy::Enqueue && action.requires_dest {
        return Err(format!(
            "menu action {key:?} cannot combine `requires_dest` with \
             `strategy = \"Enqueue\"`: the row starts immediately"
        ));
    }
    Ok(())
}
/// The definitions of one actions file, in declaration order.
///
/// A name maps to a single definition, or to an array of tables whose
/// definitions compete for that name — the form platform variants use to
/// share a key.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(transparent)]
pub(crate) struct ActionFile(IndexMap<String, Definitions>);

impl Default for ActionFile {
    fn default() -> Self {
        toml::from_str(BUNDLED_ACTIONS).unwrap()
    }
}

/// The definitions declared under one name: one table, or an array of tables.
#[derive(Debug, Clone, Default)]
struct Definitions(Vec<MenuAction>);

impl<'de> serde::Deserialize<'de> for Definitions {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        cba::bird::one_or_many::deserialize(deserializer).map(Self)
    }
}

impl ActionFile {
    /// Every definition in file order, paired with the name it declares.
    #[cfg(test)]
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &MenuAction)> {
        self.0
            .iter()
            .flat_map(|(key, defs)| defs.0.iter().map(move |action| (key.as_str(), action)))
    }
}

impl MenuActions {
    /// Load the merged menu actions: the primary actions file plus every
    /// `*.toml` in the actions folder and subfolders, merged with innermost
    /// subfolders resolved first, then sorted path order (numeric prefixes order them).
    /// The primary file's entries come first. A key defined twice by actions
    /// that can both run on this host is an error; a definition whose host
    /// rules rule it out here yields the key to one that can run, so platform
    /// variants may share a name. A missing primary file or folder yields the
    /// empty set.
    ///
    /// A file that fails to parse or redefines a live key is skipped whole
    /// and its error returned, so one bad file neither aborts loading nor
    /// hides the rest.
    ///
    /// With `filter`, actions that can never fire because every alternative
    /// fails a host rule are dropped; pass `false` to
    /// keep them so tooling can inspect them. Unfiltered sets still resolve
    /// duplicates: the definition that can run wins, and a later unusable one
    /// is ignored instead of shadowing it.
    pub fn load_all(
        primary: &std::path::Path,
        dir: &std::path::Path,
        filter: bool,
    ) -> (Self, Vec<String>) {
        let mut merged = Self::new();
        let mut live = HashSet::new();
        let mut errors = Vec::new();
        let primary_file: ActionFile = if primary.is_file() {
            match cba::bo::load_type(primary, |s| toml::from_str(s)) {
                Ok(file) => file,
                Err(e) => {
                    errors.push(e.to_string());
                    ActionFile::default()
                }
            }
        } else {
            ActionFile::default()
        };
        if let Err(e) =
            merge_action_file(&mut merged, &mut live, primary, primary_file, filter, true)
        {
            errors.push(e);
        }
        let mut files = Vec::new();
        fn collect_toml_files(
            dir: &std::path::Path,
            files: &mut Vec<std::path::PathBuf>,
        ) -> Result<(), std::io::Error> {
            if dir.is_dir() {
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    let path = entry.path();
                    if path.is_dir() {
                        collect_toml_files(&path, files)?;
                    } else if path.extension().is_some_and(|x| x == "toml") {
                        files.push(path);
                    }
                }
            }
            Ok(())
        }

        if let Err(e) = collect_toml_files(dir, &mut files)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            errors.push(format!("{}: {e}", dir.display()));
        }

        // Sort files by path component depth descending (innermost folders first),
        // breaking ties with standard lexicographical path order.
        files.sort_by(|a, b| {
            let depth_a = a.components().count();
            let depth_b = b.components().count();
            depth_b.cmp(&depth_a).then_with(|| a.cmp(b))
        });

        for path in files {
            match std::fs::read_to_string(&path) {
                Ok(content) => {
                    if let Err(e) =
                        merge_actions(&mut merged, &mut live, &path, &content, filter, false)
                    {
                        errors.push(e);
                    }
                }
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        }
        (merged, errors)
    }
}

/// Merge one actions file into the accumulated set.
///
/// `live` holds the keys claimed by a definition that can run on this host:
/// a second live definition of one key is a config error, while an unusable
/// definition yields its key so platform variants can declare the same name.
/// With `filter` set, unusable definitions are dropped entirely.
fn merge_actions(
    merged: &mut MenuActions,
    live: &mut HashSet<String>,
    path: &std::path::Path,
    content: &str,
    filter: bool,
    is_root: bool,
) -> Result<(), String> {
    let file: ActionFile =
        toml::from_str(content).map_err(|e| format!("{}: {e}", path.display()))?;
    merge_action_file(merged, live, path, file, filter, is_root)
}

fn merge_action_file(
    merged: &mut MenuActions,
    live: &mut HashSet<String>,
    path: &std::path::Path,
    file: ActionFile,
    filter: bool,
    is_root: bool,
) -> Result<(), String> {
    let stem = if is_root {
        String::new()
    } else {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    // a file merges whole or not at all: never leave half of it behind
    let mut resolved = Vec::new();
    let mut claimed = Vec::new();
    let mut file_live = live.clone();
    for (raw_key, defs) in file.0 {
        for mut action in defs.0 {
            check_definition(&raw_key, &action).map_err(|e| format!("{}: {e}", path.display()))?;
            if action.prefix == DEFAULT_PREFIX {
                action.prefix = stem.clone();
            }
            // pruning decides whether this definition can claim its key at all
            let viable = action.retain_possible_alternatives();
            if filter && !viable {
                continue;
            }
            let key = action.display_name(&raw_key);
            if viable {
                if !file_live.insert(key.clone()) {
                    return Err(format!(
                        "duplicate menu action key {key:?} in {}",
                        path.display()
                    ));
                }
            } else if merged.contains_key(&key) || claimed.contains(&key) {
                // a definition that cannot run here never shadows one that can
                continue;
            }
            claimed.push(key.clone());
            resolved.push((key, action));
        }
    }
    *live = file_live;
    for (key, action) in resolved {
        merged.insert(key, action);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::menu::MenuActions;

    #[test]
    fn has_gated_definition_yields_its_key() {
        let temp_dir = std::env::temp_dir().join("fist_test_duplicate_filtered");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("a.toml"),
            "\
            [dup]\n\
            prefix = \"\"\n\
            condition = { condition = [\"*\", \"have:no-such-program-fist\"] }\n\
            command = \"print('a')\"\n\
        ",
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("b.toml"),
            "\
            [dup]\n\
            prefix = \"\"\n\
            command = \"print('b')\"\n\
        ",
        )
        .unwrap();

        let primary = temp_dir.join("primary.toml");
        std::fs::write(&primary, "").unwrap();
        // the gated definition never loads, so the live one claims the key
        let (actions, errors) = MenuActions::load_all(&primary, &temp_dir, true);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(actions["dup"].command, "print('b')");

        // inspection keeps a definition for the key but still prefers the
        // one that can run
        let (actions, errors) = MenuActions::load_all(&primary, &temp_dir, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(actions["dup"].command, "print('b')");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn duplicate_live_keys_still_error() {
        let temp_dir = std::env::temp_dir().join("fist_test_duplicate_live");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        for file in ["a.toml", "b.toml"] {
            std::fs::write(
                temp_dir.join(file),
                "[dup]\nprefix = \"\"\ncommand = \"print(1)\"\n",
            )
            .unwrap();
        }

        let primary = temp_dir.join("primary.toml");
        std::fs::write(&primary, "").unwrap();
        for filter in [true, false] {
            let (actions, errors) = MenuActions::load_all(&primary, &temp_dir, filter);
            // the failing file is skipped whole, the first one stays
            assert_eq!(actions.len(), 1);
            assert!(errors.iter().any(|e| e.contains("duplicate")), "{errors:?}");
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    /// One file can declare several definitions of a name: an array of tables
    /// competes for the key exactly like the same definitions split across
    /// files.
    #[test]
    fn array_of_tables_yields_to_the_live_variant() {
        let temp_dir = std::env::temp_dir().join("fist_test_array_variants");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        std::fs::write(
            temp_dir.join("variants.toml"),
            "\
            [[dup]]\n\
            prefix = \"\"\n\
            condition = { condition = [\"*\", \"have:no-such-program-fist\"] }\n\
            command = \"print('gated')\"\n\
            \n\
            [[dup]]\n\
            prefix = \"\"\n\
            condition = { condition = [\"*\", \"!env:PATH\"] }\n\
            command = \"print('inverted')\"\n\
            \n\
            [[dup]]\n\
            prefix = \"\"\n\
            command = \"print('live')\"\n\
        ",
        )
        .unwrap();

        let primary = temp_dir.join("primary.toml");
        std::fs::write(&primary, "").unwrap();
        let (actions, errors) = MenuActions::load_all(&primary, &temp_dir, true);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions["dup"].command, "print('live')");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn array_of_tables_duplicate_live_keys_error() {
        let temp_dir = std::env::temp_dir().join("fist_test_array_duplicates");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        std::fs::write(
            temp_dir.join("variants.toml"),
            "\
            [[dup]]\n\
            prefix = \"\"\n\
            command = \"print(1)\"\n\
            \n\
            [[dup]]\n\
            prefix = \"\"\n\
            command = \"print(2)\"\n\
        ",
        )
        .unwrap();

        let primary = temp_dir.join("primary.toml");
        std::fs::write(&primary, "").unwrap();
        let (actions, errors) = MenuActions::load_all(&primary, &temp_dir, true);
        assert!(actions.is_empty());
        assert!(errors.iter().any(|e| e.contains("duplicate")), "{errors:?}");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn load_all_recursive_innermost_first() {
        let temp_dir = std::env::temp_dir().join("fist_test_recursive_actions");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let sub_dir = temp_dir.join("sub").join("inner");
        std::fs::create_dir_all(&sub_dir).unwrap();

        let top_file = temp_dir.join("top.toml");
        let inner_file = sub_dir.join("inner.toml");

        std::fs::write(&top_file, "[top_action]\ncommand = \"print('top')\"\n").unwrap();
        std::fs::write(
            &inner_file,
            "[inner_action]\ncommand = \"print('inner')\"\n",
        )
        .unwrap();

        let primary = temp_dir.join("primary.toml");
        std::fs::write(&primary, "").unwrap();
        let (actions, errors) = MenuActions::load_all(&primary, &temp_dir, true);
        assert!(errors.is_empty(), "unexpected load errors: {errors:?}");

        // Check both actions are present under their resolved prefixed keys
        assert!(actions.contains_key("top: top_action"));
        assert!(actions.contains_key("inner: inner_action"));

        // the default prefix resolves to the stem of the declaring file
        assert_eq!(actions["top: top_action"].prefix, "top");
        assert_eq!(actions["inner: inner_action"].prefix, "inner");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    // `have:` resolves through `which`, so the gate needs a program this host
    // certainly has; the resolution itself is platform independent, so one os
    // is enough to cover it.
    #[cfg(unix)]
    #[test]
    fn load_all_drops_failing_has_gates() {
        let temp_dir = std::env::temp_dir().join("fist_test_has_gates");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("gates.toml"),
            "\
            [installed]\n\
            condition = [\"*\", \"have:sh\"]\n\
            command = \"print('a')\"\n\
            \n\
            [missing]\n\
            condition = [\"*\", \"have:no-such-program-fist\"]\n\
            command = \"print('b')\"\n\
            \n\
            [still_possible]\n\
            condition = { any = [\n\
                { selected = \"active\", condition = [\"*\", \"have:no-such-program-fist\"] },\n\
                { selected = \"active\" },\n\
            ] }\n\
            command = \"print('c')\"\n\
            \n\
            [always]\n\
            command = \"print('d')\"\n\
        ",
        )
        .unwrap();

        let primary = temp_dir.join("primary.toml");
        std::fs::write(&primary, "").unwrap();
        let (actions, errors) = MenuActions::load_all(&primary, &temp_dir, true);
        assert!(errors.is_empty(), "unexpected load errors: {errors:?}");
        assert!(actions.contains_key("gates: installed"));
        assert!(!actions.contains_key("gates: missing"));
        // the dead alternative is stripped, the viable one keeps the action
        assert_eq!(actions["gates: still_possible"].condition.len(), 1);
        // an action with no conditions at all stays visible
        assert!(actions.contains_key("gates: always"));

        // tooling can inspect the unfiltered set
        let (unfiltered, errors) = MenuActions::load_all(&primary, &temp_dir, false);
        assert!(errors.is_empty(), "unexpected load errors: {errors:?}");
        assert!(unfiltered.contains_key("gates: missing"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn action_strategy_validation_and_fallback() {
        // Reserved transfer keys are allowed for Action, forbidden for non-Action
        let valid: MenuActions = toml::from_str(
            r#"
            [copy]
            prefix = ""
            strategy = "Action"
            command = "Copy"
            [jump]
            prefix = ""
            strategy = "Action"
            command = "Jump"
            "#,
        )
        .unwrap();
        assert_eq!(valid.len(), 2);

        for bad in [
            "[\"\"]\nstrategy = \"Action\"\ncommand = \"Copy\"\n",
            "[bad]\nstrategy = \"Action\"\ncommand = \"NotAnAction\"\n",
            "[bad]\nstrategy = \"Action\"\ncommand = \"Copy\"\nrequires_dest = true\n",
            "[bad]\nstrategy = \"Action\"\ncommand = \"Copy\"\nclose = false\n",
            "[bad]\nstrategy = \"Action\"\ncommand = \"Copy\"\noptions = [{ key = \"k\", kind = \"flag\" }]\n",
            "[copy]\ncommand = \"print(1)\"\n",
        ] {
            assert!(
                toml::from_str::<MenuActions>(bad).is_err(),
                "accepted: {bad}"
            );
        }

        // Bundled fallback loads when primary is missing, and yields to disk file when present
        let temp_dir = tempfile::tempdir().unwrap();
        let primary = temp_dir.path().join("actions.toml");
        let (fallback_loaded, errors) = MenuActions::load_all(&primary, temp_dir.path(), true);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(fallback_loaded.contains_key("new"));

        std::fs::write(&primary, "").unwrap();
        let (disk_loaded, errors) = MenuActions::load_all(&primary, temp_dir.path(), true);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(disk_loaded.is_empty());
    }
}
