use std::{collections::HashMap, path::PathBuf};

use cba::vec_;

use crate::run::{FsPane, mm_config::PromptLockedConfig};
use fist_types::{When, filters::*};
use matchmaker::config::{ShowCondition, StyleSetting};
use ratatui::style::Color;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
/// Pane-specific settings
pub struct PanesConfig {
    pub app: AppPaneSettings,
    pub files: HistoryPaneSettings,
    pub dirs: HistoryPaneSettings,
    pub nav: NavPaneSettings,
    pub find: FindPaneSettings,
    pub search: SearchPaneSettings,
    pub custom: PaneSettings,
    pub stashes: StashPaneSettings,
    pub mounts: MountPaneSettings,
}

// enter prompt by default because it is less surprising
impl Default for PanesConfig {
    fn default() -> Self {
        Self {
            app: AppPaneSettings {
                ..Default::default()
            },
            files: HistoryPaneSettings {
                ..Default::default()
            },
            dirs: HistoryPaneSettings {
                ..Default::default()
            },
            nav: NavPaneSettings::default(),
            find: FindPaneSettings {
                ..Default::default()
            },
            search: SearchPaneSettings {
                ..Default::default()
            },
            custom: PaneSettings {
                ..Default::default()
            },
            stashes: StashPaneSettings::default(),
            mounts: MountPaneSettings::default(),
        }
    }
}

const fn default_never() -> When {
    When::Never
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PaneSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this pane. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Whether to enter the prompt when switching to this pane
    #[serde(default = "default_never")]
    pub lock_prompt: When,

    /// Default preview layout index for this pane
    pub preview_layout_index: u8,
}

impl Default for PaneSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FdConfig {
    /// List of exclusion globs which should be applied.
    /// ~ can be used in lieu of $HOME.
    #[serde(default = "crate::find::fd::default_exclusions")]
    pub exclusions: Vec<String>,

    /// Arguments added to every fd command
    pub base_args: Vec<String>,

    /// The set of arguments applied to the end of `fs ::` when no `fd_args` were given.
    pub default_args: Vec<String>,
}

impl Default for FdConfig {
    fn default() -> Self {
        Self {
            exclusions: crate::find::fd::default_exclusions(),
            base_args: Vec::new(),
            default_args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FindPaneSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this pane. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Whether to enter the prompt when switching to this pane
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this pane
    pub preview_layout_index: u8,
    // ----------------------------
    /// Default visibility.
    /// - When None: show hidden files and hide ignored files when inside a git repository and the inverse otherwise
    pub default_visibility: Option<PartialVisibility>,
    /// Initial sort when entering this pane.
    pub default_sort: Option<SortOrder>,
    /// If the number of items added is less than this threshold, enable the directory watcher to auto-refresh the pane on changes.
    pub max_refresh_items_threshold: usize,
    /// If the execution time is less than this threshold (in milliseconds), enable the directory watcher to auto-refresh the pane on changes.
    #[serde(with = "crate::watcher::serde_duration_ms")]
    pub max_refresh_execution_time_threshold: std::time::Duration,

    /// When given a set of paths to search with `fs`, change the working directory to their common denominator.
    pub reduce_paths: bool,

    #[serde(flatten)]
    pub fd: FdConfig,
}

impl Default for FindPaneSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            default_visibility: None,
            default_sort: None,
            max_refresh_items_threshold: 20000,
            max_refresh_execution_time_threshold: std::time::Duration::from_millis(400), // a generous default threshold to be sure it's working
            reduce_paths: false,
            fd: FdConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RgConfig {
    /// A map of folders => globs which should be applied when in them.
    /// ~ can be used in lieu of $HOME.
    /// If a list is specified for the empty path "", that list will apply everywhere.
    /// Only one value can apply to each path.
    /// Multiple glob flags may be used. Globbing rules match .gitignore globs. Precede a glob with a ! to exclude it. If multiple globs match a file or directory, the glob given later in the command line takes precedence. Globs used via this flag are matched case insensitively. This is passed on to rg through the `--iglob` parameter.
    pub iglobs: HashMap<PathBuf, Vec<String>>,
    /// Arguments added to every rg command
    pub base_args: Vec<String>,

    /// Query when no patterns are provided. Starting with '-v ' adds the -v flag.
    pub empty_pattern: Option<String>,
    /// The set of arguments applied to the end of `fs :` when no `rg_args` were given.
    pub default_args: Vec<String>,
}

impl Default for RgConfig {
    fn default() -> Self {
        RgConfig {
            iglobs: Default::default(),
            base_args: vec_![
                "--trim",
                "--color=ansi",
                "--no-context-separator",
                "--field-context-separator=-",
            ],
            empty_pattern: None,
            default_args: Default::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchPaneSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this pane. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Whether to enter the prompt when switching to this pane
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this pane
    pub preview_layout_index: u8,
    // ----------------------------
    /// Initial visibility when entering this pane.
    ///
    /// - When None: show hidden files and hide ignored files when inside a git repository and the inverse otherwise
    pub default_visibility: Option<PartialVisibility>,
    /// Initial sort order when entering this pane.
    pub default_sort: Option<SortOrder>,
    #[serde(alias = "no_heading")]
    /// Whether to display each match on a seperate line. This can be overridden with the --one-line command line option.
    pub one_line: bool,
    /// Whether to search fixed strings by default. This can be overridden on the command line.
    pub fixed_strings: bool,

    /// Append a "'" to the query start to prevent splitting it into multiple patterns by whitespace
    pub preserve_whitespace: bool,

    /// Template to display when searching with ripgrep
    pub rg_status_template: String,
    /// Template to display when filtering with fs
    pub fs_status_template: String,

    #[serde(flatten)]
    pub rg: RgConfig,
}

impl Default for SearchPaneSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            default_visibility: None,
            default_sort: None,
            one_line: false,
            fixed_strings: false,
            preserve_whitespace: false,
            rg_status_template: String::new(),
            fs_status_template: String::new(),
            rg: RgConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NavPaneSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to enter the prompt when switching to this pane
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Whether to show the preview when switching to this pane. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Default preview layout index for this pane
    pub preview_layout_index: u8,

    // ----------------------------
    /// Initial sort order when entering this pane.
    pub default_sort: Option<SortOrder>,
    /// Default visibility.
    /// - When None: show hidden files and hide ignored files when inside a git repository and the inverse otherwise
    pub default_visibility: Option<PartialVisibility>,
    /// Glob patterns the Nav walker skips while listing (gitignore-style,
    /// matched against paths relative to the listed directory). Ignored
    /// entirely while visibility.all is engaged.
    pub ignore_patterns: Vec<String>,
}

impl Default for NavPaneSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            lock_prompt: When::Never,
            show_preview: Some(ShowCondition::Free(50)),
            preview_layout_index: 0,

            default_sort: Some(SortOrder::mtime),
            default_visibility: Default::default(),
            ignore_patterns: Default::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryPaneSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this pane. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this pane
    pub preview_layout_index: u8,
    /// Initial sort order when entering this pane.
    pub default_sort: Option<SortOrder>,
}

impl Default for HistoryPaneSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            default_sort: None,
        }
    }
}

/// What to do when stashing a path that is already present in the stash.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InsertionStrategy {
    /// Remove the existing entry and add a fresh one, moving the path to
    /// the end of the stash (newest add time).
    #[default]
    Replace,
    /// Keep the existing entry; do not add another one.
    Skip,
    /// Add another entry even if the path is already stashed.
    Duplicate,
}

/// Per-stash pane settings, keyed by stash name (the unnamed stash is "").
pub type StashPaneSettings = HashMap<String, StashPaneSetting>;

/// How a stash pane treats its entries.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StashPaneKind {
    /// While populating, delete entries whose path no longer exists from
    /// the db (in addition to hiding them).
    Prune,
    /// While populating, hide entries whose path no longer exists.
    Filter,
    /// An in-memory stash: starts empty each run and entries are shown as
    /// stored while populating.
    #[default]
    Transient,
}

/// Settings of a single stash pane, looked up by stash name.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StashPaneSetting {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this pane. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Whether to enter the prompt when switching to this pane
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this pane
    pub preview_layout_index: u8,
    // ----------------------------
    /// How the stash treats its entries while populating.
    pub kind: StashPaneKind,
    /// What to do when stashing a path that is already in the stash.
    pub insert: InsertionStrategy,
}

impl Default for StashPaneSetting {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            kind: StashPaneKind::Transient,
            insert: InsertionStrategy::Replace,
        }
    }
}

impl StashPaneSetting {
    /// Fallback applied to stash panes without a configured entry: kind
    /// Transient, insert Replace, white prompt.
    pub const DEFAULT: Self = Self {
        prompt: None,
        prompt_style: Some(StyleSetting {
            fg: Some(Color::White),
            ..StyleSetting::DEFAULT
        }),
        show_preview: None,
        lock_prompt: When::Never,
        preview_layout_index: 0,
        kind: StashPaneKind::Transient,
        insert: InsertionStrategy::Replace,
    };
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppPaneSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this pane. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this pane
    pub preview_layout_index: u8,
    // ----------------------------
    /// Locked-prompt overrides for the app pane, layered over the global
    /// `[prompt_locked]` config.
    #[serde(default)]
    pub prompt_locked: PromptLockedConfig,
    // ----------------------------
    pub app_scan_directories: Vec<PathBuf>,
    /// Only list apps whose icon file can be resolved. Defaults to true on macOS.
    pub require_icon: bool,
}

impl Default for AppPaneSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            prompt_locked: PromptLockedConfig::default(),
            app_scan_directories: Vec::new(),
            require_icon: cfg!(target_os = "macos"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MountPaneSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this pane. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this pane
    pub preview_layout_index: u8,
    /// Period between discovery passes while the pane is open (`0`: refresh on
    /// entry and on manual refresh only).
    #[serde(with = "crate::watcher::serde_duration_ms")]
    pub poll_ms: std::time::Duration,
}

impl Default for MountPaneSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            poll_ms: std::time::Duration::from_millis(2000),
        }
    }
}

// -------------------------------------------------------------------

impl PanesConfig {
    pub fn prompt(
        &self,
        pane: &FsPane,
    ) -> Option<String> {
        match pane {
            FsPane::Custom { .. } => self.custom.prompt.clone(),
            FsPane::Find { .. } => self.find.prompt.clone(),
            FsPane::Files { .. } => self.files.prompt.clone(),
            FsPane::Folders { .. } => self.dirs.prompt.clone(),
            FsPane::Apps { .. } => self.app.prompt.clone(),
            FsPane::Nav { .. } => self.nav.prompt.clone(),
            FsPane::Search { .. } => self.search.prompt.clone(),
            FsPane::Stash { stash_name, .. } => Some(
                self.stash_setting(stash_name)
                    .prompt
                    .clone()
                    .unwrap_or_else(|| format!("{stash_name}> ")),
            ),
            FsPane::Mounts { .. } => self.mounts.prompt.clone(),
        }
    }

    pub fn prompt_style(
        &self,
        pane: &FsPane,
    ) -> Option<StyleSetting> {
        match pane {
            FsPane::Custom { .. } => self.custom.prompt_style,
            FsPane::Find { .. } => self.find.prompt_style,
            FsPane::Files { .. } => self.files.prompt_style,
            FsPane::Folders { .. } => self.dirs.prompt_style,
            FsPane::Apps { .. } => self.app.prompt_style,
            FsPane::Nav { .. } => self.nav.prompt_style,
            FsPane::Search { .. } => self.search.prompt_style,
            FsPane::Stash { stash_name, .. } => self.stash_setting(stash_name).prompt_style,
            FsPane::Mounts { .. } => self.mounts.prompt_style,
        }
    }

    pub fn locks_prompt(
        &self,
        pane: &FsPane,
    ) -> When {
        match pane {
            FsPane::Custom { .. } => self.custom.lock_prompt,
            FsPane::Find { .. } => self.find.lock_prompt,
            FsPane::Files { .. } => self.files.lock_prompt,
            FsPane::Folders { .. } => self.dirs.lock_prompt,
            FsPane::Apps { .. } => self.app.lock_prompt,
            FsPane::Nav { .. } => self.nav.lock_prompt,
            FsPane::Search { .. } => self.search.lock_prompt,
            FsPane::Stash { stash_name, .. } => self.stash_setting(stash_name).lock_prompt,
            FsPane::Mounts { .. } => self.mounts.lock_prompt,
        }
    }

    pub fn show_preview(
        &self,
        pane: &FsPane,
    ) -> Option<ShowCondition> {
        match pane {
            FsPane::Custom { .. } => self.custom.show_preview,
            FsPane::Find { .. } => self.find.show_preview,
            FsPane::Files { .. } => self.files.show_preview,
            FsPane::Folders { .. } => self.dirs.show_preview,
            FsPane::Apps { .. } => self.app.show_preview,
            FsPane::Nav { .. } => self.nav.show_preview,
            FsPane::Search { .. } => self.search.show_preview,
            FsPane::Stash { stash_name, .. } => self.stash_setting(stash_name).show_preview,
            FsPane::Mounts { .. } => self.mounts.show_preview,
        }
    }

    pub fn default_visibility(
        &self,
        pane: &FsPane,
    ) -> Option<PartialVisibility> {
        match pane {
            // todo: lowpri: maybe we aggregate more than just apps later, and add visibility
            FsPane::Custom { .. }
            | FsPane::Apps { .. }
            | FsPane::Files { .. }
            | FsPane::Folders { .. }
            | FsPane::Stash { .. }
            | FsPane::Mounts { .. } => None,
            FsPane::Find { .. } => self.find.default_visibility,
            FsPane::Nav { .. } => self.nav.default_visibility,
            FsPane::Search { .. } => self.search.default_visibility,
        }
    }

    pub fn default_sort(
        &self,
        pane: &FsPane,
    ) -> Option<SortOrder> {
        match pane {
            // todo: lowpri: maybe we aggregate more than just apps later, and add visibility
            FsPane::Nav { .. } => self.nav.default_sort,
            FsPane::Search { .. } => self.search.default_sort,
            FsPane::Find { .. } => self.find.default_sort,
            FsPane::Files { .. } => self.files.default_sort,
            FsPane::Folders { .. } => self.dirs.default_sort,
            _ => None,
        }
    }

    pub fn preview_layout_index(
        &self,
        pane: &FsPane,
    ) -> u8 {
        match pane {
            FsPane::Custom { .. } => self.custom.preview_layout_index,
            FsPane::Find { .. } => self.find.preview_layout_index,
            FsPane::Files { .. } => self.files.preview_layout_index,
            FsPane::Folders { .. } => self.dirs.preview_layout_index,
            FsPane::Apps { .. } => self.app.preview_layout_index,
            FsPane::Nav { .. } => self.nav.preview_layout_index,
            FsPane::Search { .. } => self.search.preview_layout_index,
            FsPane::Stash { stash_name, .. } => self.stash_setting(stash_name).preview_layout_index,
            FsPane::Mounts { .. } => self.mounts.preview_layout_index,
        }
    }

    /// Settings for the stash pane `name`. Stashes without an entry fall
    /// back to the default setting.
    pub fn stash_setting(
        &self,
        name: &str,
    ) -> &StashPaneSetting {
        self.stashes.get(name).unwrap_or(&StashPaneSetting::DEFAULT)
    }
}
