//! `fs :tool links` — trace symlink chains to their origin.
//!
//! Prints every path in each chain (input first, final target last) followed by
//! a separator. Hard-linked entries are highlighted in red when color is active.

use std::{
    ffi::OsString,
    fs::Metadata,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
};

use cba::{bath::PathExt, ebog};
use clap::{Parser, ValueEnum};
use crossterm::style::Stylize;

use crate::{
    abspath::AbsPath,
    cli::{clap_helpers::parse_separator, paths::current_exe},
    errors::CliError,
    utils::path::follow_symlink_chain,
};

#[derive(ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorMode {
    /// Color when stdout is a terminal.
    #[default]
    Auto,
    /// Always emit ANSI color codes.
    Always,
    /// Never emit ANSI color codes.
    Never,
}

/// Trace symlink chains to their origin.
#[derive(Parser, Debug)]
#[command(about = "Trace symlink chains to their origin")]
pub struct LinksArgs {
    /// Paths to trace.
    #[arg(value_name = "PATH", required = true)]
    pub paths: Vec<PathBuf>,

    /// Separator printed after each path (supports backslash escapes).
    #[arg(short, long, value_name = "SEP", default_value = "\\n", value_parser = parse_separator)]
    pub sep: String,

    /// When to color hard-linked entries.
    #[arg(long, value_enum, default_value_t = ColorMode::Auto)]
    pub color: ColorMode,
}

/// Entry point for `fs :tool links`.
pub fn handle(mut args: Vec<OsString>) -> Result<(), CliError> {
    let path = current_exe().basename();
    args.insert(0, format!("{path} :tool links").into());

    let args = LinksArgs::parse_from(args);
    run(args)
}

fn run(args: LinksArgs) -> Result<(), CliError> {
    let color = match args.color {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => std::io::stdout().is_terminal(),
    };

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut failed = false;

    for input in &args.paths {
        let Ok(meta) = std::fs::symlink_metadata(input) else {
            ebog!("Path does not exist: {}", input.display());
            failed = true;
            continue;
        };

        let mut nodes: Vec<PathBuf> = vec![input.clone()];
        if meta.file_type().is_symlink() {
            nodes.extend(
                follow_symlink_chain(input)
                    .into_iter()
                    .map(|p| <AbsPath as AsRef<Path>>::as_ref(&p).to_path_buf()),
            );
        }

        for node in &nodes {
            let hardlinked = std::fs::symlink_metadata(node)
                .map(|m| is_hardlinked(&m))
                .unwrap_or(false);
            let rendered = node.display().to_string();

            if hardlinked && color {
                write!(out, "{}{}", rendered.red(), args.sep)?;
            } else {
                write!(out, "{rendered}{}", args.sep)?;
            }
        }
    }
    out.flush()?;

    if failed {
        Err(CliError::Handled)
    } else {
        Ok(())
    }
}

fn is_hardlinked(meta: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        !meta.is_dir() && meta.nlink() > 1
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}
