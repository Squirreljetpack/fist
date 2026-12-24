use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use cba::{StringError, bring::split::join_with_single_quotes};
use matchmaker::preview::AppendOnly;

use crate::{
    abspath::AbsPath,
    lua::{LuaFn, compile_script},
    run::{
        item::PathItem,
        policy::Capabilities,
        state::{GLOBAL, HideMetadata, InitialPreserveWhitespaceInSearch, STACK, STORE, sort},
    },
};
use fist_types::{
    When,
    filetypes::FileTypeArg,
    filters::{SortOrder, Visibility},
};

/// PartialEq is defined by discriminant
#[derive(Debug)]
pub enum FsView {
    Custom {
        cwd: AbsPath,
        stored: Option<AppendOnly<PathItem>>,
        /// Some = spawn and read its stdout; None = read stdin
        cmd: Option<(OsString, Vec<OsString>)>,
        /// Watch the listed paths' parent directories and re-run the command on changes (never for piped stdin)
        watch: bool,
        complete: Arc<AtomicBool>,
        input: (String, u32), // input, INDEX

        // experimental
        sort: SortOrder,
        vis: Visibility,

        transform: Option<LuaFn>,
        tail_sep: Option<char>,
        input_sep: Option<char>,
    },
    Find {
        cwd: AbsPath,
        complete: Arc<AtomicBool>,
        input: (String, u32), // input, INDEX

        sort: SortOrder,
        vis: Visibility,
        types: Vec<FileTypeArg>,
        paths: Vec<OsString>,
        fd_args: Vec<OsString>,
        transform: Option<LuaFn>,
    },
    Search {
        cwd: AbsPath,
        input: (String, u32), // input, INDEX
        filtering: bool,

        sort: SortOrder,
        vis: Visibility,

        paths: Vec<PathBuf>,
        context: [usize; 2],
        case: When,
        patterns: Vec<String>,
        fixed_strings: bool,
        one_line: bool,

        rg: Vec<OsString>,
        complete: Arc<AtomicBool>,
        is_initial: std::cell::RefCell<bool>,
    },
    Files {
        sort: SortOrder,
        input: (String, u32), // input, INDEX
    },
    Folders {
        sort: SortOrder,
        input: (String, u32), // input, INDEX
    },
    Programs {
        sort: SortOrder,
        /// Files collected for the programs view ("open with" targets) — opened
        /// with the program accepted in this view.
        pending: Vec<AbsPath>,
    },
    /// Listing of a named stash from the `stashes` db table.
    /// No visibility: entries are explicit additions, not directory contents.
    Stash {
        stash_name: String,
        sort: SortOrder,
        input: (String, u32), // input, INDEX
    },
    /// The mount registry: volumes, extractions and configured custom mounts,
    /// with derived liveness. No cwd — rows are absolute.
    Mounts {
        sort: SortOrder,
        input: (String, u32), // input, INDEX
        allow_exec: bool,
    },
    Nav {
        cwd: AbsPath,
        sort: SortOrder,
        vis: Visibility,
        input: (String, u32), // input, INDEX
        complete: Arc<AtomicBool>,
        depth: usize,
    },
}

impl FsView {
    /// Converts cwd to normalized absolute and stores it
    /// Executes cmd, otherwise populates from stdin
    pub fn new_custom(
        cwd: AbsPath,
        visibility: Visibility,
        cmd: Option<(OsString, Vec<OsString>)>,
        keep_store: bool,
        watch: bool,
        sort: SortOrder,
        transform: Option<String>,
        tail_sep: Option<char>,
        input_sep: Option<char>,
    ) -> Self {
        Self::Custom {
            cwd,
            stored: keep_store.then(Default::default),
            cmd,
            watch,
            vis: visibility,
            sort,
            complete: Default::default(),
            input: Default::default(),
            transform: compile_script("--transform", transform),
            tail_sep,
            input_sep,
        }
    }

    /// Programs view preloaded with the files to open once a program is picked.
    pub fn new_programs(pending: Vec<AbsPath>) -> Self {
        Self::Programs {
            sort: SortOrder::none,
            pending,
        }
    }

    /// Stash views start on the default sort (insertion order by add time);
    /// sorting is applied nucleo-side like Nav/fd views.
    pub fn new_stash(stash_name: String) -> Self {
        Self::Stash {
            stash_name,
            sort: SortOrder::none,
            input: (String::new(), 0),
        }
    }

    pub fn new_fd_full(
        cwd: AbsPath,
        vis: Visibility,
        sort: Option<SortOrder>,
        types: Vec<FileTypeArg>,
        paths: Vec<OsString>,
        fd: Vec<OsString>,
        transform: Option<String>,
    ) -> Self {
        Self::Find {
            cwd,
            complete: Default::default(),
            input: Default::default(),
            sort: sort.unwrap_or_default(),
            vis,
            types,
            paths,
            fd_args: fd,
            transform: compile_script("--transform", transform),
        }
    }

    /// Create a fd view in the current directory
    pub fn new_fd(
        cwd: AbsPath,
        sort: SortOrder,
        vis: Visibility,
    ) -> Self {
        Self::Find {
            paths: vec![cwd.inner().into(), ".".into()], // last is pattern
            cwd,
            complete: Default::default(),
            input: Default::default(),
            sort,
            vis: vis.validated(),
            types: Default::default(),
            fd_args: vec![],
            transform: None,
        }
    }

    pub fn new_rg(
        cwd: AbsPath,
        sort: SortOrder,
        vis: Visibility,
        //
        mut paths: Vec<PathBuf>,
        query: String,
        patterns: Vec<String>,
        filtering: bool,
        //
        context: [usize; 2],
        case: When,
        one_line: bool,
        fixed_strings: bool,
        //
        rg: Vec<OsString>,
    ) -> Self {
        if paths.is_empty() {
            paths.push(cwd.inner());
        }
        // rg cannot size-sort: an inherited size order (e.g. from a
        // size-sorted Nav/Find source) drops to the default insertion order
        let sort = if Self::search_sort_options().contains(&sort) {
            sort
        } else {
            SortOrder::none
        };
        Self::Search {
            cwd,
            input: (query, 0),
            filtering,

            sort,
            vis: vis.validated(),

            paths,
            context,
            case,
            patterns,
            one_line,
            fixed_strings,

            rg,
            complete: Default::default(),
            is_initial: true.into(),
        }
    }

    pub fn new_nav(
        cwd: AbsPath,
        vis: Visibility,
        sort: SortOrder,
    ) -> Self {
        Self::Nav {
            cwd,
            sort,
            vis: vis.validated(),
            depth: 1,
            input: Default::default(),
            complete: Default::default(),
        }
    }

    /// History views start on the default sort (frecency); the CLI `fs
    /// files/folders` paths apply an explicit sort via [`Self::sort`].
    pub fn new_history(folders: bool) -> Self {
        if folders {
            Self::Folders {
                sort: SortOrder::none,
                input: (String::new(), 0),
            }
        } else {
            Self::Files {
                sort: SortOrder::none,
                input: (String::new(), 0),
            }
        }
    }

    /// The mount registry view: registry order (newest first), no sort.
    pub fn new_mounts() -> Self {
        Self::Mounts {
            sort: SortOrder::none,
            input: (String::new(), 0),
            allow_exec: false,
        }
    }
}

// ------ Utilities
impl FsView {
    #[inline]
    pub fn sort_order(&self) -> SortOrder {
        match self {
            FsView::Custom { sort, .. }
            | FsView::Find { sort, .. }
            | FsView::Search { sort, .. }
            | FsView::Files { sort, .. }
            | FsView::Folders { sort, .. }
            | FsView::Programs { sort, .. }
            | FsView::Stash { sort, .. }
            | FsView::Mounts { sort, .. }
            | FsView::Nav { sort, .. } => *sort,
        }
    }

    /// Sets the initial sort order for a new view.
    ///
    /// - Coming from or entering Programs/History, or when the previous view was on
    ///   default sort (`HideMetadata.is_some()`): applies the view's configured
    ///   default sort, setting `HideMetadata`.
    /// - When the previous view had actively engaged/unhidden sort (`HideMetadata.is_none()`):
    ///   inherits the current sort order (if supported by this view), keeping `HideMetadata` unhidden.
    pub fn set_initial_sort(mut self) -> Self {
        let from_app_or_history = STACK::with_current(FsView::is_programs_or_history);

        let default_sort = GLOBAL::cfg().views.default_sort(&self).unwrap_or_default();

        let new_sort = if from_app_or_history
            || self.is_programs_or_history()
            || STORE::contains::<HideMetadata>()
        {
            STORE::set(HideMetadata);
            default_sort
        } else {
            let current_sort = sort::get_sort().order;
            if self.sort_options().contains(&current_sort) {
                current_sort
            } else {
                STORE::set(HideMetadata);
                default_sort
            }
        };

        *self.sort_mut() = new_sort;
        self
    }

    /// Whether this view draws from the programs/history databases.
    fn is_programs_or_history(&self) -> bool {
        matches!(
            self,
            FsView::Programs { .. } | FsView::Files { .. } | FsView::Folders { .. }
        )
    }

    #[inline]
    pub fn sort_mut(&mut self) -> &mut SortOrder {
        match self {
            FsView::Custom { sort, .. }
            | FsView::Find { sort, .. }
            | FsView::Search { sort, .. }
            | FsView::Files { sort, .. }
            | FsView::Folders { sort, .. }
            | FsView::Programs { sort, .. }
            | FsView::Stash { sort, .. }
            | FsView::Mounts { sort, .. }
            | FsView::Nav { sort, .. } => sort,
        }
    }

    /// Validate and apply a CLI-specified sort. Errors when the order is not
    /// one of this view type's supported orders (see [`Self::sort_options`]).
    pub fn sort(
        mut self,
        order: SortOrder,
    ) -> Result<Self, StringError> {
        if !self.sort_options().contains(&order) {
            return Err(format!(
                "Invalid sort order '{}' for the {} view",
                order,
                self.view_name()
            )
            .into());
        }
        *self.sort_mut() = order;
        Ok(self)
    }

    /// Mode tag used by mode-tagged binds (`nav^^...`).
    pub fn mode(&self) -> &'static str {
        match self {
            FsView::Custom { .. } => "custom",
            FsView::Find { .. } => "find",
            FsView::Search { .. } => "search",
            FsView::Files { .. } => "files",
            FsView::Folders { .. } => "dirs",
            FsView::Programs { .. } => "programs",
            FsView::Stash { .. } => "stash",
            FsView::Mounts { .. } => "mount",
            FsView::Nav { .. } => "nav",
        }
    }

    /// Static view name used in CLI error messages.
    fn view_name(&self) -> &'static str {
        match self {
            FsView::Custom { .. } => "custom",
            FsView::Find { .. } => "fd",
            FsView::Search { .. } => "rg",
            FsView::Files { .. } => "files",
            FsView::Folders { .. } => "folders",
            FsView::Programs { .. } => "programs",
            FsView::Stash { .. } => "stash",
            FsView::Mounts { .. } => "mounts",
            FsView::Nav { .. } => "nav",
        }
    }

    /// The directory this view lists, when it lists one.
    #[inline]
    pub fn cwd(&self) -> Option<&Path> {
        match self {
            FsView::Nav { cwd, .. }
            | FsView::Custom { cwd, .. }
            | FsView::Find { cwd, .. }
            | FsView::Search { cwd, .. } => Some(cwd.as_ref()),

            FsView::Files { .. }
            | FsView::Folders { .. }
            | FsView::Programs { .. }
            | FsView::Stash { .. }
            | FsView::Mounts { .. } => None,
        }
    }

    #[inline]
    pub fn vis(&self) -> Option<Visibility> {
        match self {
            FsView::Custom { vis, .. }
            | FsView::Find { vis, .. }
            | FsView::Search { vis, .. }
            | FsView::Nav { vis, .. } => Some(*vis),

            FsView::Files { .. }
            | FsView::Folders { .. }
            | FsView::Programs { .. }
            | FsView::Stash { .. }
            | FsView::Mounts { .. } => None,
        }
    }

    #[inline]
    pub fn supports_vis(&self) -> bool {
        matches!(
            self,
            FsView::Nav { .. }
                | FsView::Custom { .. }
                | FsView::Find { .. }
                | FsView::Search { .. }
        )
    }

    #[inline]
    pub fn supports_sort(&self) -> bool {
        !self.sort_options().is_empty()
    }

    /// Capabilities this view can meaningfully expose. Combined with the
    /// current tier's capabilities to build the action filter.
    pub fn supported_capabilities(&self) -> Capabilities {
        match self {
            FsView::Nav { .. }
            | FsView::Find { .. }
            | FsView::Search { .. }
            | FsView::Files { .. }
            | FsView::Folders { .. }
            | FsView::Stash { .. }
            | FsView::Custom { .. } => Capabilities::all(),
            FsView::Programs { .. } => {
                let mut caps =
                    Capabilities::all() - Capabilities::FS_MUTATE - Capabilities::MOUNT_OPS;
                if !GLOBAL::cfg().views.programs.multi {
                    caps -= Capabilities::MULTI_SELECT;
                }
                caps
            }
            FsView::Mounts { allow_exec, .. } => {
                let mut caps = Capabilities::all() - Capabilities::FS_MUTATE - Capabilities::EXEC;
                if *allow_exec {
                    caps |= Capabilities::EXEC;
                }
                if !GLOBAL::cfg().views.mounts.multi {
                    caps -= Capabilities::MULTI_SELECT;
                }
                caps
            }
        }
    }

    /// The sort orders this view type can engage — the single source of
    /// truth for the overlay list, the `n/m/a/s` keys, CLI/config validation,
    /// and [`Self::supports_sort`].
    ///
    /// - Search views delegate to rg's own flags (`--sort`/`--sortr`), which
    ///   have no size sort.
    /// - db views order via SQL; `size` means entry count, `none` frecency,
    ///   and mtime has no SQL arm (see [`SortOrder::label`]).
    pub fn sort_options(&self) -> &'static [SortOrder] {
        match self {
            FsView::Search { .. } => Self::search_sort_options(),
            FsView::Files { .. } | FsView::Folders { .. } | FsView::Programs { .. } => &[
                SortOrder::name,
                // SQL-sorted db views: `size` means entry count, `none`
                // frecency, and `mtime` most recently inserted (reverse
                // rowid, see crud.rs)
                SortOrder::mtime,
                SortOrder::atime,
                SortOrder::size,
                SortOrder::none,
            ],
            // Mounts keeps registry order: no sort options.
            FsView::Mounts { .. } => &[],
            // Stash is nucleo-sorted like Nav/fd
            FsView::Stash { .. }
            | FsView::Nav { .. }
            | FsView::Find { .. }
            | FsView::Custom { .. } => &[
                SortOrder::name,
                SortOrder::mtime,
                SortOrder::atime,
                SortOrder::size,
                SortOrder::none,
            ],
        }
    }

    /// Whether this view orders via SQL (files/folders/programs), which labels
    /// `size` as `count` and `none` as `frecency` (see [`SortOrder::label`]).
    #[inline]
    pub fn uses_sql_sort(&self) -> bool {
        matches!(
            self,
            FsView::Files { .. } | FsView::Folders { .. } | FsView::Programs { .. }
        )
    }

    /// Resolve a user-facing sort label — the options overlay's display name
    /// — to one of this view's supported orders.
    pub fn sort_for_label(
        &self,
        label: &str,
    ) -> Option<SortOrder> {
        let db = self.uses_sql_sort();
        self.sort_options()
            .iter()
            .copied()
            .find(|order| order.label(db).eq_ignore_ascii_case(label))
    }

    /// Sort options of [`FsView::Search`] — usable without a view instance
    /// (CLI/config validation chokepoint).
    pub fn search_sort_options() -> &'static [SortOrder] {
        &[
            SortOrder::name,
            SortOrder::mtime,
            SortOrder::atime,
            SortOrder::none,
        ]
    }

    /// Whether changing this view's sort requires repopulating it.
    #[inline]
    pub fn is_externally_sorted(&self) -> bool {
        matches!(
            self,
            FsView::Files { .. }
                | FsView::Folders { .. }
                | FsView::Programs { .. }
                | FsView::Search { .. }
        )
    }

    /// Whether populate has finished injecting items — used by the selection
    /// refill to wait out async populates. db views populate in one batch and
    /// don't track completion.
    #[inline]
    pub fn is_complete(&self) -> bool {
        match self {
            FsView::Custom { complete, .. }
            | FsView::Find { complete, .. }
            | FsView::Search { complete, .. }
            | FsView::Nav { complete, .. } => complete.load(std::sync::atomic::Ordering::Acquire),
            FsView::Files { .. }
            | FsView::Folders { .. }
            | FsView::Programs { .. }
            | FsView::Stash { .. }
            | FsView::Mounts { .. } => true,
        }
    }

    #[inline]
    pub fn stability_threshold(&self) -> u32 {
        // 0 -> always sort
        match self {
            FsView::Files { .. }
            | FsView::Folders { .. }
            | FsView::Programs { .. }
            | FsView::Mounts { .. } => 5,
            FsView::Search {
                filtering, sort, ..
            } => {
                if *filtering {
                    if matches!(sort, SortOrder::none) {
                        0
                    } else {
                        GLOBAL::cfg().interface.stability_threshold
                    }
                } else {
                    u32::MAX
                }
            }
            FsView::Custom { .. } => GLOBAL::cfg().interface.stability_threshold, // maybe
            FsView::Nav { sort, .. } | FsView::Find { sort, .. } | FsView::Stash { sort, .. } => {
                if matches!(sort, SortOrder::none) {
                    0
                } else {
                    GLOBAL::cfg().interface.stability_threshold
                }
            }
        }
    }

    /// Whether the view sits on its configured default-sort override, with a
    /// `none` default never counting. This is the state that hides the metadata
    /// column ([`HideMetadata`]) until the first explicit re-sort.
    #[inline]
    pub fn on_default_sort(&self) -> bool {
        GLOBAL::cfg()
            .views
            .default_sort(self)
            .is_some_and(|d| d != SortOrder::none && self.sort_order() == d)
    }

    #[inline]
    pub fn should_cancel_input_entering_dir(&self) -> bool {
        true
        // todo: lowpri: allow customizing?
    }

    /// initialize input on new view, see [`crate::run::reload::fs_post_reload_new`]
    pub fn get_input(&self) -> String {
        match self {
            FsView::Custom { input, .. }
            | FsView::Find { input, .. }
            | FsView::Nav { input, .. }
            | FsView::Files { input, .. }
            | FsView::Folders { input, .. }
            | FsView::Stash { input, .. }
            | FsView::Mounts { input, .. } => input.0.clone(),

            FsView::Search {
                input,
                patterns,
                filtering,
                ..
            } => {
                if *filtering {
                    input.0.clone()
                } else {
                    let mut s = join_with_single_quotes(patterns);
                    if GLOBAL::cfg().views.search.preserve_whitespace
                        || STORE::take::<InitialPreserveWhitespaceInSearch>().is_some()
                    {
                        if !s.starts_with('\'') && !s.chars().any(|c| c.is_whitespace()) {
                            s.insert(0, '\'');
                        }
                    };
                    s
                }
            }
            _ => String::new(),
        }
    }

    pub fn vis_mut(&mut self) -> Option<&mut Visibility> {
        match self {
            FsView::Custom { vis, .. }
            | FsView::Find { vis, .. }
            | FsView::Search { vis, .. }
            | FsView::Nav { vis, .. } => Some(vis),

            FsView::Files { .. }
            | FsView::Folders { .. }
            | FsView::Programs { .. }
            | FsView::Stash { .. }
            | FsView::Mounts { .. } => None,
        }
    }
}

// --------------------BOILERPLATE-------------------------------

impl PartialEq for FsView {
    fn eq(
        &self,
        other: &Self,
    ) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}
impl Eq for FsView {}
