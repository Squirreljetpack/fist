use std::{collections::HashMap, path::PathBuf};

use cba::vec_;

use crate::run::{FsView, policy::UiTier};
use fist_types::{When, filters::*};
use matchmaker::config::{ShowCondition, StyleSetting};
use ratatui::style::Color;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
/// View-specific settings
pub struct ViewsConfig {
    pub programs: ProgramsViewSettings,
    pub files: HistoryViewSettings,
    pub dirs: HistoryViewSettings,
    pub nav: NavViewSettings,
    pub find: FindViewSettings,
    pub search: SearchViewSettings,
    pub custom: ViewSettings,
    pub stashes: StashViewSettings,
    pub mounts: MountViewSettings,
}

// enter prompt by default because it is less surprising
impl Default for ViewsConfig {
    fn default() -> Self {
        Self {
            programs: ProgramsViewSettings {
                ..Default::default()
            },
            files: HistoryViewSettings {
                ..Default::default()
            },
            dirs: HistoryViewSettings {
                ..Default::default()
            },
            nav: NavViewSettings::default(),
            find: FindViewSettings {
                ..Default::default()
            },
            search: SearchViewSettings {
                ..Default::default()
            },
            custom: ViewSettings {
                ..Default::default()
            },
            stashes: StashViewSettings::default(),
            mounts: MountViewSettings::default(),
        }
    }
}

const fn default_never() -> When {
    When::Never
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ViewSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this view. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Whether to enter the prompt when switching to this view
    #[serde(default = "default_never")]
    pub lock_prompt: When,

    /// Default preview layout index for this view
    pub preview_layout_index: u8,
    /// Watch the parent directories of listed paths and re-run a command-backed producer on changes.
    /// Piped stdin is never watched.
    pub watch: bool,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            watch: false,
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
pub struct FindViewSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this view. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Whether to enter the prompt when switching to this view
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this view
    pub preview_layout_index: u8,
    // ----------------------------
    /// Default visibility.
    /// - When None: show hidden files and hide ignored files when inside a git repository and the inverse otherwise
    pub default_visibility: Option<PartialVisibility>,
    /// Initial sort when entering this view.
    pub default_sort: Option<SortOrder>,
    /// If the number of items added is less than this threshold, enable the directory watcher to auto-refresh the view on changes.
    pub max_refresh_items_threshold: usize,
    /// If the execution time is less than this threshold (in milliseconds), enable the directory watcher to auto-refresh the view on changes.
    #[serde(with = "crate::watcher::serde_duration_ms")]
    pub max_refresh_execution_time_threshold: std::time::Duration,

    /// When given a set of paths to search with `fs`, change the working directory to their common denominator.
    pub reduce_paths: bool,

    #[serde(flatten)]
    pub fd: FdConfig,
}

impl Default for FindViewSettings {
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
pub struct SearchViewSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this view. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Whether to enter the prompt when switching to this view
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this view
    pub preview_layout_index: u8,
    // ----------------------------
    /// Initial visibility when entering this view.
    ///
    /// - When None: show hidden files and hide ignored files when inside a git repository and the inverse otherwise
    pub default_visibility: Option<PartialVisibility>,
    /// Initial sort order when entering this view.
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

impl Default for SearchViewSettings {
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
pub struct NavViewSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to enter the prompt when switching to this view
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Whether to show the preview when switching to this view. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Default preview layout index for this view
    pub preview_layout_index: u8,

    // ----------------------------
    /// Initial sort order when entering this view.
    pub default_sort: Option<SortOrder>,
    /// Default visibility.
    /// - When None: show hidden files and hide ignored files when inside a git repository and the inverse otherwise
    pub default_visibility: Option<PartialVisibility>,
    /// Glob patterns the Nav walker skips while listing (gitignore-style,
    /// matched against paths relative to the listed directory). Ignored
    /// entirely while visibility.all is engaged.
    pub ignore_patterns: Vec<String>,
    /// When enabled, if all entries in the scanned directory have a numeric
    /// character immediately after their longest common prefix, sort by name.
    pub sort_numeric_by_name: bool,
}

impl Default for NavViewSettings {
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
            sort_numeric_by_name: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryViewSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this view. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this view
    pub preview_layout_index: u8,
    /// Initial sort order when entering this view.
    pub default_sort: Option<SortOrder>,
}

impl Default for HistoryViewSettings {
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

/// Per-stash view settings, keyed by stash name (the unnamed stash is "").
pub type StashViewSettings = HashMap<String, StashViewSetting>;

/// How a stash view treats its entries.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StashViewKind {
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

/// Settings of a single stash view, looked up by stash name.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StashViewSetting {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this view. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Whether to enter the prompt when switching to this view
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this view
    pub preview_layout_index: u8,
    // ----------------------------
    /// How the stash treats its entries while populating.
    pub kind: StashViewKind,
    /// What to do when stashing a path that is already in the stash.
    pub insert: InsertionStrategy,
}

impl Default for StashViewSetting {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            kind: StashViewKind::Transient,
            insert: InsertionStrategy::Replace,
        }
    }
}

impl StashViewSetting {
    /// Fallback applied to stash views without a configured entry: kind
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
        kind: StashViewKind::Transient,
        insert: InsertionStrategy::Replace,
    };
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProgramsViewSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this view. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    /// Whether to enter the prompt when switching to this view
    #[serde(default = "default_never")]
    pub lock_prompt: When,

    /// Default preview layout index for this view
    pub preview_layout_index: u8,
    // ----------------------------
    pub programs_scan_directories: Vec<PathBuf>,
    /// Only list programs whose icon file can be resolved. Defaults to true on macOS.
    pub require_icon: bool,
    /// Capability tier applied on entry to the programs view.
    pub ui_tier: UiTier,
    /// Allow multi-select in the programs view.
    pub multi: bool,
}

impl Default for ProgramsViewSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            programs_scan_directories: Vec::new(),
            require_icon: cfg!(target_os = "macos"),
            ui_tier: UiTier::Restricted,
            multi: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MountViewSettings {
    /// Input prompt
    pub prompt: Option<String>,
    /// Style of the input prompt
    pub prompt_style: Option<StyleSetting>,
    /// Whether to show the preview when switching to this view. (Default: inherit).
    pub show_preview: Option<ShowCondition>,
    #[serde(default = "default_never")]
    pub lock_prompt: When,
    /// Default preview layout index for this view
    pub preview_layout_index: u8,
    /// Period between discovery passes while the view is open (`0`: refresh on
    /// entry and on manual refresh only).
    #[serde(with = "crate::watcher::serde_duration_ms")]
    pub poll_ms: std::time::Duration,
    /// Whether a pass also lists unmounted filesystems the system reports as
    /// mountable rows (udisks2 on Linux, `diskutil` on macOS).
    pub show_unmounted_volumes: bool,
    /// Allow multi-select in the mounts view.
    pub multi: bool,
}

impl Default for MountViewSettings {
    fn default() -> Self {
        Self {
            prompt: None,
            prompt_style: None,
            show_preview: None,
            lock_prompt: When::Never,
            preview_layout_index: 0,
            poll_ms: std::time::Duration::from_millis(2000),
            show_unmounted_volumes: false,
            multi: false,
        }
    }
}

// -------------------------------------------------------------------

impl ViewsConfig {
    pub fn prompt(
        &self,
        view: &FsView,
    ) -> Option<String> {
        match view {
            FsView::Custom { .. } => self.custom.prompt.clone(),
            FsView::Find { .. } => self.find.prompt.clone(),
            FsView::Files { .. } => self.files.prompt.clone(),
            FsView::Folders { .. } => self.dirs.prompt.clone(),
            FsView::Programs { .. } => self.programs.prompt.clone(),
            FsView::Nav { .. } => self.nav.prompt.clone(),
            FsView::Search { .. } => self.search.prompt.clone(),
            FsView::Stash { stash_name, .. } => Some(
                self.stash_setting(stash_name)
                    .prompt
                    .clone()
                    .unwrap_or_else(|| format!("{stash_name}> ")),
            ),
            FsView::Mounts { .. } => self.mounts.prompt.clone(),
        }
    }

    pub fn prompt_style(
        &self,
        view: &FsView,
    ) -> Option<StyleSetting> {
        match view {
            FsView::Custom { .. } => self.custom.prompt_style,
            FsView::Find { .. } => self.find.prompt_style,
            FsView::Files { .. } => self.files.prompt_style,
            FsView::Folders { .. } => self.dirs.prompt_style,
            FsView::Programs { .. } => self.programs.prompt_style,
            FsView::Nav { .. } => self.nav.prompt_style,
            FsView::Search { .. } => self.search.prompt_style,
            FsView::Stash { stash_name, .. } => self.stash_setting(stash_name).prompt_style,
            FsView::Mounts { .. } => self.mounts.prompt_style,
        }
    }

    pub fn locks_prompt(
        &self,
        view: &FsView,
    ) -> When {
        match view {
            FsView::Custom { .. } => self.custom.lock_prompt,
            FsView::Find { .. } => self.find.lock_prompt,
            FsView::Files { .. } => self.files.lock_prompt,
            FsView::Folders { .. } => self.dirs.lock_prompt,
            FsView::Programs { .. } => self.programs.lock_prompt,
            FsView::Nav { .. } => self.nav.lock_prompt,
            FsView::Search { .. } => self.search.lock_prompt,
            FsView::Stash { stash_name, .. } => self.stash_setting(stash_name).lock_prompt,
            FsView::Mounts { .. } => self.mounts.lock_prompt,
        }
    }

    pub fn show_preview(
        &self,
        view: &FsView,
    ) -> Option<ShowCondition> {
        match view {
            FsView::Custom { .. } => self.custom.show_preview,
            FsView::Find { .. } => self.find.show_preview,
            FsView::Files { .. } => self.files.show_preview,
            FsView::Folders { .. } => self.dirs.show_preview,
            FsView::Programs { .. } => self.programs.show_preview,
            FsView::Nav { .. } => self.nav.show_preview,
            FsView::Search { .. } => self.search.show_preview,
            FsView::Stash { stash_name, .. } => self.stash_setting(stash_name).show_preview,
            FsView::Mounts { .. } => self.mounts.show_preview,
        }
    }

    pub fn default_visibility(
        &self,
        view: &FsView,
    ) -> Option<PartialVisibility> {
        match view {
            // todo: lowpri: maybe we aggregate more than just programs later, and add visibility
            FsView::Custom { .. }
            | FsView::Programs { .. }
            | FsView::Files { .. }
            | FsView::Folders { .. }
            | FsView::Stash { .. }
            | FsView::Mounts { .. } => None,
            FsView::Find { .. } => self.find.default_visibility,
            FsView::Nav { .. } => self.nav.default_visibility,
            FsView::Search { .. } => self.search.default_visibility,
        }
    }

    pub fn default_sort(
        &self,
        view: &FsView,
    ) -> Option<SortOrder> {
        match view {
            // todo: lowpri: maybe we aggregate more than just programs later, and add visibility
            FsView::Nav { .. } => self.nav.default_sort,
            FsView::Search { .. } => self.search.default_sort,
            FsView::Find { .. } => self.find.default_sort,
            FsView::Files { .. } => self.files.default_sort,
            FsView::Folders { .. } => self.dirs.default_sort,
            _ => None,
        }
    }

    pub fn preview_layout_index(
        &self,
        view: &FsView,
    ) -> u8 {
        match view {
            FsView::Custom { .. } => self.custom.preview_layout_index,
            FsView::Find { .. } => self.find.preview_layout_index,
            FsView::Files { .. } => self.files.preview_layout_index,
            FsView::Folders { .. } => self.dirs.preview_layout_index,
            FsView::Programs { .. } => self.programs.preview_layout_index,
            FsView::Nav { .. } => self.nav.preview_layout_index,
            FsView::Search { .. } => self.search.preview_layout_index,
            FsView::Stash { stash_name, .. } => self.stash_setting(stash_name).preview_layout_index,
            FsView::Mounts { .. } => self.mounts.preview_layout_index,
        }
    }

    /// Settings for the stash view `name`. Stashes without an entry fall
    /// back to the default setting.
    pub fn stash_setting(
        &self,
        name: &str,
    ) -> &StashViewSetting {
        self.stashes.get(name).unwrap_or(&StashViewSetting::DEFAULT)
    }
}
