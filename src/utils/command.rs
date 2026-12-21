use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use cba::broc::SHELL;

static CUSTOM_SHELL: OnceLock<Vec<OsString>> = OnceLock::new();
static NONINTERACTIVE_SHELL: OnceLock<Vec<OsString>> = OnceLock::new();

fn default_shell() -> Vec<OsString> {
    let (def_sh, def_arg) = &*SHELL;
    vec![OsString::from(def_sh), OsString::from(def_arg)]
}

fn resolve_shell(shell: &[String]) -> Vec<OsString> {
    if shell.first().is_some_and(|s| !s.is_empty()) {
        shell.iter().map(OsString::from).collect()
    } else {
        default_shell()
    }
}

/// Configure the shells used for foreground interactive commands (`misc.shell`)
/// and non-interactive/background commands (`misc.noninteractive_shell`).
/// Empty entries fall back to [`SHELL`].
pub fn init_shell(
    shell: &[String],
    noninteractive_shell: &[String],
) {
    let _ = CUSTOM_SHELL.set(resolve_shell(shell));
    let _ = NONINTERACTIVE_SHELL.set(resolve_shell(noninteractive_shell));
}

fn build_shell_command(
    shell: &[OsString],
    script: &str,
) -> std::process::Command {
    let mut cmd = std::process::Command::new(&shell[0]);
    cmd.args(&shell[1..]).arg(script);
    #[cfg(unix)]
    cmd.arg("");
    cmd
}

/// Build `(program, args)` to run `script` through `misc.noninteractive_shell`
/// (falling back to [`SHELL`]), appending the empty `$0` placeholder on unix.
pub fn script_parts(script: &str) -> (OsString, Vec<OsString>) {
    let shell = NONINTERACTIVE_SHELL.get_or_init(default_shell);
    let mut args = Vec::with_capacity(shell.len() + usize::from(cfg!(unix)));
    args.extend_from_slice(&shell[1..]);
    args.push(OsString::from(script));

    // The placeholder keeps `$0` clear so arguments appended later reach the
    // script as `$1`..`$n`, whichever shell runs it.
    #[cfg(unix)]
    args.push(OsString::new());

    (shell[0].clone(), args)
}

/// Build a [`std::process::Command`] to run `script` through `misc.shell` when
/// `interactive` is true, or `misc.noninteractive_shell` when false (both
/// falling back to [`SHELL`]), appending the empty `$0` placeholder on unix.
pub fn command_from_script(
    script: &str,
    interactive: bool,
) -> std::process::Command {
    let shell = if interactive {
        CUSTOM_SHELL.get_or_init(default_shell)
    } else {
        NONINTERACTIVE_SHELL.get_or_init(default_shell)
    };
    build_shell_command(shell, script)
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

/// Stderr sink for a spawned command: the command log file, inherited stderr
/// when explicitly configured, or `None` when unconfigured or the log cannot be
/// opened.
pub fn command_log_stderr() -> Option<Stdio> {
    match COMMAND_STDERR.get()? {
        CommandStderr::Inherit => Some(Stdio::inherit()),
        CommandStderr::Log { path, max_size } => {
            match open_log_file(
                path,
                LogOpenMode::Append {
                    max_size: *max_size,
                },
            ) {
                Ok(file) => Some(Stdio::from(file)),
                Err(e) => {
                    log::error!("Failed to open command log {}: {e}", path.display());
                    None
                }
            }
        }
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
