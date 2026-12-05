use std::{collections::HashMap, path::Path};

use cba::bo::load_type_or_default;

/// One custom mount definition in `mounts.toml`.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CustomMount {
    /// Command printing the active mount target path on stdout (empty when inactive).
    pub target: String,
    /// Command to mount.
    pub mount: String,
    /// Command to unmount.
    pub unmount: String,
    /// Command to force-unmount (`Delete`); when empty, force unmount is unsupported.
    pub force_unmount: String,
    /// Unmount on `fs` exit when this process ran the mount command.
    pub cleanup: bool,
}

/// Top-level map loaded from `mounts.toml`, keyed by custom mount name.
pub type MountsConfig = HashMap<String, CustomMount>;

/// Load custom mount definitions from `path`, falling back to an empty map when
/// absent or invalid.
pub fn load_mounts_config(path: &Path) -> MountsConfig {
    if !path.is_file() {
        return MountsConfig::new();
    }
    load_type_or_default(path, None, |s| toml::from_str(s))
}
