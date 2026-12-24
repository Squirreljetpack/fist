use std::{ffi::OsString, path::PathBuf};

use clap::{ArgAction, Args, Parser, Subcommand};

use crate::{
    cli::{
        SubTool,
        clap_helpers::*,
        paths::{BINARY_SHORT, config_path, mm_cfg_path},
    },
    db::DbTable,
    run::policy::UiTier,
};
use fist_types::filters::SortOrder;
use fist_types::{When, filetypes::FileTypeArg, filters::PartialVisibility};

// #[derive(Parser, Debug)]
// #[command(version, about, long_about = None)]
// #[command(disable_help_subcommand = true)]
// #[command(disable_help_flag = true)]
pub struct Cli {
    // #[command(subcommand)]
    pub subcommand: SubCmd,
    // #[command(flatten)]
    pub opts: CliOpts,
    // #[arg(long, action = ArgAction::Help)]
    // pub help: (),
}

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
#[command(disable_help_subcommand = true)]
#[command(disable_help_flag = true)]
pub struct CliWithDefault {
    #[command(subcommand)]
    pub subcommand: Option<SubCmd>,
    #[command(flatten)]
    pub opts: CliOpts,
    #[command(flatten)]
    pub dopts: DefaultCommand,
}

impl Cli {
    pub fn parse_custom() -> Self {
        let CliWithDefault {
            subcommand,
            opts,
            dopts,
        } = CliWithDefault::parse();
        if let Some(subcommand) = subcommand {
            Cli { subcommand, opts }
        } else {
            Cli {
                subcommand: SubCmd::Default(dopts),
                opts,
            }
        }
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_subcommand = true)]
#[command(disable_help_flag = true)]
pub struct NavCli {
    #[command(flatten)]
    pub args: DefaultCommand,
    #[command(flatten)]
    pub opts: CliOpts,
}

#[derive(Debug, Args, Default, Clone)]
pub struct CliOpts {
    /// Reduce the verbosity level.
    #[arg(short, global = true, conflicts_with = "verbose", action = ArgAction::Count)]
    pub quiet: u8,
    /// Increase the verbosity level.
    #[arg(short, global = true, conflicts_with = "quiet", action = ArgAction::Count)]
    pub verbose: u8,

    /// config path
    #[arg(
        long,
        global = true,
        value_name = "PATH",
        default_value_os_t = config_path().to_path_buf()
    )]
    pub config: PathBuf,
    /// matchmaker config path
    #[arg(
        long,
        global = true,
        value_name = "PATH",
        default_value_os_t = mm_cfg_path().to_path_buf()
    )]
    pub mm_config: PathBuf,

    /// If piped, prints the current configuration.
    /// Otherwise, writes default settings to disk, skipping existing files.
    #[arg(long)]
    pub dump_config: bool,

    #[arg(long, global = true, default_value_t)]
    pub style: ClapStyleOverride,

    #[arg(
        long,
        global = true,
        num_args = 0..=1,
        default_missing_value = "true",
        value_name = "ORIENTATION"
    )]
    pub fullscreen: Option<Option<bool>>,

    #[arg(long, global = true, value_name = "WHEN")]
    /// Lock the prompt at startup.
    pub lock_prompt: Option<When>,

    #[arg(long, global = true)]
    /// Swap Accept and Print actions
    pub alt_accept: bool,

    /// Capability tier restricting the available actions.
    #[arg(long = "ui-tier", global = true, default_value_t = UiTier::Full)]
    pub ui_tier: UiTier,

    #[command(flatten)]
    pub output: OutputOpts,
}

#[derive(Debug, Args, Default, Clone)]
pub struct OutputOpts {
    /// Separator printed after each result.
    #[arg(long, alias = "os", global = true, value_parser = parse_separator)]
    pub output_sep: Option<String>,
    /// Output template for printed results.
    #[arg(long, global = true)]
    pub format: Option<String>,
    /// Program used to open files on accept.
    #[arg(long, global = true)]
    pub opener: Option<String>,
}

/// Prefix on `--opener` marking the opener as detached.
const DETACH_PREFIX: char = '!';

impl OutputOpts {
    /// Explicit `--opener` override with a leading [`DETACH_PREFIX`] stripped off,
    /// paired with whether to spawn detached; `None` when `--opener` was omitted.
    pub fn explicit_opener_parts(&self) -> Option<(Option<&str>, bool)> {
        let opener = self.opener.as_deref()?;
        let detach = opener.starts_with(DETACH_PREFIX);
        let opener = opener.strip_prefix(DETACH_PREFIX).unwrap_or(opener);
        Some((Some(opener).filter(|o| !o.trim().is_empty()), detach))
    }

    /// Opener program override and detach flag for open actions, defaulting to
    /// `"!"` (`(None, true)`) when `--opener` was omitted.
    pub fn opener_parts(&self) -> (Option<&str>, bool) {
        self.explicit_opener_parts().unwrap_or((None, true))
    }
}

/// Verbosity level used when neither `-v`/`-q` nor `FS_VERBOSITY` is given.
pub const DEFAULT_VERBOSITY: u8 = 4;

impl CliOpts {
    /// Resolved verbosity level: [`DEFAULT_VERBOSITY`] shifted by `-v`/`-q`,
    /// or `FS_VERBOSITY` when neither flag is given.
    pub fn verbosity(&self) -> u8 {
        if self.quiet == 0 && self.verbose == 0 {
            std::env::var("FS_VERBOSITY")
                .ok()
                .and_then(|env| env.parse::<u8>().ok())
                .unwrap_or(DEFAULT_VERBOSITY)
        } else {
            (DEFAULT_VERBOSITY + self.verbose).saturating_sub(self.quiet)
        }
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Subcommand, Debug)]
pub enum SubCmd {
    #[command(name = ":open", visible_aliases = [":o"])]
    Open(OpenCmd),
    #[command(name = ":file")]
    Files(FilesCmd),
    #[command(name = ":dir")] // shell script wraps this with z
    Dirs(DirsCmd),
    /// Find and browse. (Default)
    #[command(name = ":fd", visible_aliases = ["::"])]
    Default(DefaultCommand),
    /// Browse a piped listing or a command's output.
    #[command(name = ":custom", visible_aliases = [":c"])]
    Custom(CustomCommand),
    #[command(name = ":rg", visible_aliases = [":"])]
    Rg(SearchCommand),
    #[command(name =  ":tool", visible_aliases = [":t"])]
    Tools(ToolsCmd),
}

/// Stats and database records (parsed by `:tool info`)
#[derive(Debug, Parser, Default, Clone)]
pub struct InfoCmd {
    /// history sort order.
    #[arg(long, default_value_t)]
    pub sort: SortOrder,
    /// history table to display.
    pub table: Option<DbTable>,
    #[arg(short, long)]
    /// maximum history entries to display.
    pub limit: Option<usize>,
    /// Don't print decorations.
    #[arg(short, long)]
    pub minimal: bool,
    // intro: slideshow showing some important keys in a table?
}

/// Launch programs and files
#[derive(Debug, Parser, Default, Clone)]
pub struct OpenCmd {
    /// files to open.
    pub files: Vec<OsString>,

    #[arg(long)]
    pub list: bool,

    /// initial query.
    // #[arg(long, default_value_t)]
    // pub query: String,
    #[arg(long, action = ArgAction::Help)]
    pub help: (),
}

/// Recent folders
#[derive(Debug, Parser, Default, Clone)]
pub struct DirsCmd {
    /// history sort order.
    #[arg(long)]
    pub sort: Option<SortOrder>,

    #[arg(
        short,
        long,
        value_enum,
        num_args = 0..=1,
        default_missing_value = "_"
    )]
    pub list: Option<ListMode>,

    /// resolve the query before opening the interface: accept the best match
    /// (printed, or opened with `--opener`), falling through when nothing matches.
    #[arg(long)]
    pub cd: bool,

    #[arg(long, hide = true, default_value_t)]
    pub initial_input: String,

    /// initial query.
    #[arg(trailing_var_arg = true)]
    pub query: Vec<String>,
    #[arg(long, action = ArgAction::Help)]
    pub help: (),
}
/// Recent files
#[derive(Debug, Parser, Default, Clone)]
pub struct FilesCmd {
    /// history sort order.
    #[arg(long)]
    pub sort: Option<SortOrder>,
    #[arg(
        short,
        long,
        value_enum,
        num_args = 0..=1,
        default_missing_value = "_"
    )]
    pub list: Option<ListMode>,

    /// resolve the query before opening the interface: accept the best match
    /// (printed, or opened with `--opener`), falling through when nothing matches.
    #[arg(long)]
    pub cd: bool,

    /// initial query.
    #[arg(long, default_value_t)]
    pub query: String,
    #[arg(long, action = ArgAction::Help)]
    pub help: (),
}

/// Full text search
#[derive(Debug, Parser, Default, Clone)]
pub struct SearchCommand {
    #[command(flatten)]
    pub vis: PartialVisibility,

    #[arg(long)]
    pub sort: Option<SortOrder>,

    // todo: lowpri: rg supports -t and globs, but its a bit awkward so we currently require users to specify manually thru rg_args
    // #[arg(short = 't', long = "types", value_delimiter = ',')]
    // pub types: Vec<FileTypeArg>,
    /// Files or directories to search in.
    #[arg(short = 'p', long = "path")]
    pub paths: Vec<PathBuf>,

    /// Patterns to search (`rg -e`).
    #[arg(value_name = "PATTERNS")]
    pub patterns: Vec<String>,

    /// Args passed on verbatim to rg.
    #[arg(last = true, value_name = "RG_ARGS")]
    pub rg: Vec<OsString>,

    // top level rg args reexposed for convenience
    #[command(flatten)]
    pub case: CaseArgs,
    #[command(flatten)]
    pub context: ContextArgs,
    /// Display each match on a separate line.
    /// Alias: `-1`
    #[arg(long)]
    pub one_line: Option<bool>,

    /// Enable fixed string matching
    #[arg(
        long = "fixed-strings",
        action = ArgAction::SetTrue,
        overrides_with = "no_fixed_strings"
    )]
    fixed_strings: bool,

    /// Disable fixed string matching
    #[arg(
        long = "no-fixed-strings",
        action = ArgAction::SetTrue, // Both set to true when passed
        overrides_with = "fixed_strings"
    )]
    no_fixed_strings: bool,

    /// Prepend ' to query start.
    #[arg(long)]
    pub preserve_whitespace: bool,
    /// Execute in the deepest directory common to all given paths
    #[arg(long)]
    pub rebase: bool,

    #[arg(long, action = ArgAction::SetTrue)]
    pub filtering: bool,

    #[arg(short = '1', long = "no-heading", hide = true)]
    pub _no_heading_alias: bool,

    #[arg(long)]
    pub list: bool,
    /// initial query.
    #[arg(long, default_value_t)]
    pub query: String,

    /// Don't try to read paths from stdin.
    #[arg(long, default_value_t)]
    pub no_read: bool,

    #[arg(long, action = ArgAction::Help)]
    pub help: (),
}

impl SearchCommand {
    pub fn fixed_strings(&self) -> Option<bool> {
        if self.fixed_strings {
            Some(true)
        } else if self.no_fixed_strings {
            Some(false)
        } else {
            None
        }
    }
}

/// Browse listed files from standard input, the current directory, or fd.
#[derive(Debug, Parser, Default, Clone)]
#[command(
    override_usage = format!("{BINARY_SHORT} [OPTIONS] [PATHS]... [PATTERN] [-- <FD_ARGS>...]")
)]
pub struct DefaultCommand {
    #[arg(long)]
    pub sort: Option<SortOrder>,
    #[command(flatten)]
    pub vis: PartialVisibility,

    /// print the first match.
    #[arg(long)]
    pub cd: bool,

    /// restrict search to certain file types and extensions
    /// (`:t types` to list).
    #[arg(short = 't', long = "types", value_delimiter = ',')]
    pub types: Vec<FileTypeArg>,

    #[arg(value_name = "PATH")]
    /// Paths to search in. Searches the current directory if none specified (and not otherwise configured).
    pub paths: Vec<OsString>,

    /// Args passed on verbatim to fd.
    #[arg(last = true, value_name = "FD_ARGS")]
    // its neat that this works: using -- passes to fd only if paths has entries which is exactly what we want
    pub fd: Vec<OsString>,

    /// Lua transform (path, tail) -> (path?, display?, tail?)
    #[arg(long)]
    pub transform: Option<String>,

    #[arg(long)]
    pub list: bool,
    #[arg(long, action = ArgAction::Help)]
    pub help: (),
}

/// Browse a piped listing or the output of a command.
#[derive(Debug, Parser, Default, Clone)]
pub struct CustomCommand {
    /// Command to run and read from; empty = read stdin.
    #[arg(trailing_var_arg = true, value_name = "CMD")]
    pub cmd: Vec<OsString>,
    /// print the first match.
    #[arg(long)]
    pub cd: bool,

    #[arg(long)]
    pub sort: Option<SortOrder>,

    /// Lua transform (path, tail) -> (path, display, tail).
    #[arg(long)]
    pub transform: Option<String>,

    /// Delimiter used to split off the input into a (path, tail) pair.
    #[arg(long, alias = "ts")]
    pub tail_sep: Option<char>,

    /// Split the stream on this character instead of newlines.
    #[arg(long, alias = "is")]
    pub input_sep: Option<char>,

    /// Store rows in memory (default: true if stdin).
    #[arg(long)]
    pub store: Option<bool>,

    /// Watch directories containing listed paths and re-run on changes.
    #[arg(long)]
    pub watch: Option<bool>,

    #[arg(long, action = ArgAction::Help)]
    pub help: (),
}

/// Plugins and utilities
#[derive(Debug, Parser)]
pub struct ToolsCmd {
    #[command(subcommand)]
    pub tool: Option<SubTool>,
    #[arg(long, action = ArgAction::Help)]
    pub help: (),
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<OsString>,
}
