use std::{ffi::OsString, path::PathBuf};

use clap::{ArgAction, ArgGroup, Parser};

use crate::{db::DbTable, lessfilter::Preset};

#[derive(Debug, Parser, Default, Clone)]
pub struct ShellCommand {
    /// Name for jump function.
    #[arg(long, default_value_t = String::from("z"))]
    pub z_name: String,
    /// Arguments passed to `fs ::` when z is invoked with a trailing `.`
    #[arg(long, default_value_t = String::from("-F --style=colors"))]
    pub z_dot_args: String,
    /// Arguments passed to `fs ::` when z is invoked with a trailing `./`
    #[arg(long, default_value_t = String::from("-u"))]
    pub z_slash_args: String,
    /// Arguments passed to `fs :dir` for the interactive jump menu
    #[arg(long, default_value_t = String::from("--sort atime --style=colors"))]
    pub z_dir_args: String,

    /// Name for the history open function.
    #[arg(long, default_value_t = String::from("Z"))]
    pub open_name: String,
    /// Arguments passed to the history views opened by the open function
    #[arg(long, default_value_t = String::from("--sort=atime"))]
    pub open_args: String,
    /// Command used by open function
    #[arg(long, default_value_t = default_open_cmd())]
    pub open_cmd: String,

    /// Bind for the directory widget [default: ⇧+←]
    #[arg(long)]
    pub dir_widget_bind: Option<String>,
    /// Bind for the file widget [default: ⇧+→]
    #[arg(long)]
    pub file_widget_bind: Option<String>,
    /// Bind for the rg widget [default: ⇧+↓]
    #[arg(long)]
    pub rg_widget_bind: Option<String>,

    #[arg(long)]
    pub file_open_cmd: Option<String>,
    #[arg(long)]
    pub rg_open_cmd: Option<String>,
    /// Arguments passed to `fs ::` when dir widget is invoked
    #[arg(long, default_value_t = String::from("-F --style=colors -u --follow"))]
    pub dir_widget_args: String,
    /// Arguments passed to `fs ::` when file widget is invoked
    #[arg(long, default_value_t = String::from("--alt-accept -f --style=icon-colors --follow -- ."))]
    pub file_widget_args: String,
    /// Arguments passed to `fs :` when rg widget is invoked
    #[arg(long, default_value_t = String::from("-1 --fullscreen --style=colors --preserve-whitespace"))]
    pub rg_widget_args: String,

    #[arg(long, default_value_t)]
    pub aliases: bool,
    /// Name for nav function.
    #[arg(long, default_value_t = String::from("x"))]
    pub nav_name: String,

    #[arg(long)]
    pub shell: Option<String>,
}

#[derive(Debug, Parser, Default, Clone)]
pub struct LessfilterCommand {
    #[arg(value_name = "PRESET")]
    pub preset: Preset,

    /// Arguments to pass to the first executed command (experimental).
    #[arg(short = 'a', long = "arg")]
    pub args: Vec<OsString>,

    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub paths: Vec<PathBuf>,

    /// Whether to record the visited file in the history database.
    /// `--record=true` records regardless of `tracked_presets`; `--record=false`
    /// leaves it to the caller (the TUI records successful runs itself);
    /// omitted, the preset's membership in `tracked_presets` decides.
    #[arg(long, action = clap::ArgAction::Set)]
    pub record: Option<bool>,

    /// Print the detected filetype and resolved action plan without executing
    /// anything.
    #[arg(long, action = ArgAction::SetTrue)]
    pub diagnose: bool,

    #[arg(long, action = ArgAction::SetTrue)]
    pub tty: bool,

    // Some(true) => Always show header at top
    // Some(false) => Never show header
    // None => action-dependent
    #[arg(long, action = clap::ArgAction::Set)]
    pub header: Option<bool>,
}

#[derive(Debug, Parser, Clone)]
#[command(group(
    ArgGroup::new("target")
    .required(true)
    .multiple(true)
    .args(["paths", "glob", "reset", "prune"])
))]
pub struct BumpCommand {
    /// path to bump.
    #[arg(value_name = "PATH", conflicts_with_all = ["glob", "reset", "prune"])]
    pub paths: Vec<PathBuf>,

    /// glob pattern to bump or filter --prune.
    #[arg(short, long)]
    pub glob: Option<String>,

    /// amount to bump by, 0 to clear.
    /// With --prune, this sets a minimum survival score threshold.
    #[arg(short, long, default_value_t = 1)]
    pub count: i32,

    /// reset the database.
    #[arg(long, conflicts_with_all = ["paths", "glob", "prune"])]
    pub reset: bool,

    /// prune missing entries with score below threshold.
    #[arg(long)]
    pub prune: bool,

    /// table matched on by the glob.
    #[arg(last(true))]
    pub table: Option<DbTable>,
}

#[derive(Debug, Parser, Default, Clone)]
pub struct TypesCommand {}

/// Default value for `open_cmd`: this binary's file name + `:tool lessfilter edit`.
fn default_open_cmd() -> String {
    let bin = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| crate::cli::paths::BINARY_SHORT.to_string());

    format!("{bin} :tool lessfilter edit")
}

/// How `--follow` resolves symlinks before trashing.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowMode {
    /// Delete each symlink's immediate target as well.
    Default,
    /// Display the symlink chain for each input that is a symlink, then exit without trashing.
    Show,
    /// Delete each symlink chain to its end.
    Recursive,
}

#[derive(Debug, Parser, Default, Clone)]
pub struct TrashCommand {
    /// Paths to trash.
    #[arg(value_name = "PATH")]
    pub paths: Vec<PathBuf>,

    /// No prompt when when trash fails.
    #[arg(short, long)]
    pub quiet: bool,

    /// Abort early on failure.
    #[arg(short, long)]
    pub abort: bool,

    /// Delete when when trash fails.
    #[arg(short, long)]
    pub force: bool,

    /// Resolve symlinks before trashing.
    #[arg(long, short = 's', value_enum)]
    pub follow: Option<FollowMode>,
}
