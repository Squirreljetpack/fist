// split out so that build.rs can mock these subcommands with their actual structs
use clap::{Args, Subcommand};
use std::{ffi::OsString, path::PathBuf};

/// Run a menu action directly from the shell.
#[derive(Args, Debug, Clone)]
pub struct ActionCommand {
    /// Menu label, prefix included (`image: to png`, `flatten`).
    pub name: String,
    /// Destination directory for actions that write somewhere.
    #[arg(long, value_name = "DIR")]
    pub to: Option<PathBuf>,
    /// Paths to pass to the action; defaults to the current directory.
    /// Use `--` before paths that look like options.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub paths: Vec<PathBuf>,
    #[arg(long, action = clap::ArgAction::Help)]
    pub help: (),
}

#[derive(Subcommand, Debug, Clone, strum::Display)]
// lowercase keeps the clap command names and the fuzzy picker's strum
// Display in lockstep (DiskSpace -> diskspace, ShowBinds -> showbinds)
#[command(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum SubTool {
    /// List directory (eza wrapper)
    #[command(alias = "lz")]
    Liza {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Dump the initialization code for your shell
    Shell {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Context and preset dependent file handler
    #[command(alias = "lf")]
    Lessfilter {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Bump history entries
    Bump {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Trash files with timed fallback prompts.
    Trash {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Show binds.
    #[command(arg(clap::Arg::new("help").long("help").action(clap::ArgAction::Help)))]
    ShowBinds,
    /// List mappings supported by the --type parameter.
    Types {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Disk usage: compute directory sizes concurrently and print them.
    #[command(alias = "ds")]
    DiskSpace {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Trace symlink chains to their origin.
    Links {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Stats and database records.
    Info {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Mounts and extractions.
    #[command(arg(clap::Arg::new("help").long("help").action(clap::ArgAction::Help)))]
    Mount,
    /// Validate configuration and scripts; exits non-zero on errors.
    #[command(arg(clap::Arg::new("help").long("help").action(clap::ArgAction::Help)))]
    Check,
    /// Write default configs (TTY) or print resolved config (piped).
    #[command(arg(clap::Arg::new("help").long("help").action(clap::ArgAction::Help)))]
    Dump,
    /// Show resolved configuration paths.
    #[command(arg(clap::Arg::new("help").long("help").action(clap::ArgAction::Help)))]
    Paths,
    /// Run a menu action directly (name as shown in the menu).
    Action(ActionCommand),
}
