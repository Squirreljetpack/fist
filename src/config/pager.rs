use std::sync::LazyLock;

use crate::cli::paths::pager_cfg_path;

/// Configure the built-in (`minus`) pager.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PagerConfig {
    /// Show line numbers.
    pub line_numbers: bool,

    /// Start in follow mode: auto-scroll as new output arrives.
    pub follow: bool,

    /// Footer prompt text. Unset shows "alt-h for help, q to quit"; `""` leaves
    /// the footer row blank.
    pub prompt: Option<String>,

    /// Wrap long lines. When false, long lines scroll horizontally.
    pub wrap: bool,

    /// Enable horizontal mouse wheel scrolling (`scroll:left` / `scroll:right`).
    pub mouse_horizontal_scroll: bool,

    /// Queries with no uppercase characters match case-insensitively; queries
    /// with uppercase stay case-sensitive.
    pub smart_case: bool,

    /// Copy the mouse selection on release instead of waiting for `y`.
    pub copy_on_select: bool,
}

impl Default for PagerConfig {
    fn default() -> Self {
        Self {
            line_numbers: false,
            follow: false,
            prompt: None,
            wrap: false,
            mouse_horizontal_scroll: false,
            smart_case: true,
            copy_on_select: false,
        }
    }
}

static PAGER_CFG: LazyLock<PagerConfig> = LazyLock::new(|| {
    let path = pager_cfg_path();
    let parsed: Option<PagerConfig> = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| toml::from_str(&s).ok());
    let Some(mut cfg) = parsed else {
        log::error!(
            "Failed to parse pager config at {}; using defaults",
            path.display()
        );
        return PagerConfig::default();
    };
    // The pager reserves one row for the prompt and rejects embedded newlines.
    cfg.prompt = cfg.prompt.map(|s| s.replace(['\n', '\r'], " "));
    cfg
});

/// Pager config from [`pager_cfg_path`], parsed once on first use.
pub fn pager_cfg() -> &'static PagerConfig {
    &PAGER_CFG
}
