use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use cba::broc::SHELL;

/// [`tokio::process::Command`] counterpart of `cba`'s `Command::from_script`,
/// always using the default [`SHELL`] (fist has no configurable shell).
pub fn tokio_from_script(script: &str) -> tokio::process::Command {
    let (def_sh, def_arg) = &*SHELL;

    let mut cmd = tokio::process::Command::new(def_sh);
    cmd.arg(def_arg);
    cmd.arg(script);

    #[cfg(unix)]
    cmd.arg("");

    cmd
}

/// How [`open_log_file`] opens its target file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogOpenMode {
    /// Truncate the file on open.
    Truncate,
    /// Open with `O_APPEND`; if `max_size > 0` and the file exceeds `max_size`,
    /// truncate it in place via `set_len(0)` before returning.
    Append { max_size: u64 },
}

/// Open a log file for writing.
///
/// In [`LogOpenMode::Append`], the file is opened with `O_APPEND` first so
/// concurrent writers do not overwrite each other and the inode stays intact
/// across platforms (including Windows where unlinking an open file enters
/// delete-pending). When `max_size > 0` and the file exceeds `max_size`, it is
/// truncated in place with `set_len(0)`.
pub fn open_log_file(
    path: &Path,
    mode: LogOpenMode,
) -> std::io::Result<File> {
    match mode {
        LogOpenMode::Append { max_size } => {
            let file = OpenOptions::new().create(true).append(true).open(path)?;
            if max_size > 0 && file.metadata().is_ok_and(|m| m.len() > max_size) {
                let _ = file.set_len(0);
            }
            Ok(file)
        }
        LogOpenMode::Truncate => OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path),
    }
}

enum CommandStderr {
    Log { path: PathBuf, max_size: u64 },
    Inherit,
}

static COMMAND_STDERR: OnceLock<CommandStderr> = OnceLock::new();

/// Configure spawned commands to log stderr to `path` (truncated in place on
/// open when over `max_size`).
pub fn init_command_log(
    path: PathBuf,
    max_size: u64,
) {
    let _ = COMMAND_STDERR.set(CommandStderr::Log { path, max_size });
}

/// Configure spawned commands to inherit stderr (e.g. under `-v` / `-q`).
pub fn init_command_stderr_inherit() {
    let _ = COMMAND_STDERR.set(CommandStderr::Inherit);
}

fn open_command_log(
    path: &Path,
    max_size: u64,
) -> Option<File> {
    match open_log_file(path, LogOpenMode::Append { max_size }) {
        Ok(file) => Some(file),
        Err(e) => {
            log::error!("Failed to open command log {}: {e}", path.display());
            None
        }
    }
}

fn open_null_sink() -> Option<File> {
    #[cfg(windows)]
    const NULL_PATH: &str = "NUL";
    #[cfg(not(windows))]
    const NULL_PATH: &str = "/dev/null";

    OpenOptions::new().write(true).open(NULL_PATH).ok()
}

/// File handle for redirecting a process's stderr: the command log file, the
/// null device when unconfigured or the log cannot be opened, or `None` when
/// stderr is configured to inherit (e.g. under `-v` / `-q`).
pub fn command_stderr_file() -> Option<File> {
    match COMMAND_STDERR.get() {
        Some(CommandStderr::Inherit) => None,
        Some(CommandStderr::Log { path, max_size }) => {
            open_command_log(path, *max_size).or_else(open_null_sink)
        }
        None => open_null_sink(),
    }
}

/// Stderr sink for a spawned command: the command log file, inherited stderr
/// when explicitly configured, or `None` when unconfigured or the log cannot be
/// opened.
pub fn command_log_stderr() -> Option<Stdio> {
    match COMMAND_STDERR.get()? {
        CommandStderr::Inherit => Some(Stdio::inherit()),
        CommandStderr::Log { path, max_size } => open_command_log(path, *max_size).map(Stdio::from),
    }
}

/// Forwards a child's stderr to this process's stderr in a background thread,
/// flagging `wrote` when anything is passed through.
pub fn forward_stderr(
    mut reader: impl std::io::Read + Send + 'static,
    wrote: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        use std::io::Write;

        let mut buf = [0u8; 4096];
        let mut err = std::io::stderr();
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    wrote.store(true, Ordering::Relaxed);
                    let _ = err.write_all(&buf[..n]);
                    let _ = err.flush();
                }
            }
        }
    });
}
