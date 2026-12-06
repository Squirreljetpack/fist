use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    Arc, Mutex, OnceLock,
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

/// Open a log file for writing.
///
/// In append mode, the file is opened with `O_APPEND` so concurrent writers do
/// not overwrite each other; if `max_size > 0` and the existing file exceeds
/// `max_size`, it is unlinked first so existing open handles keep their inode
/// while this process starts a fresh file.
pub fn open_log_file(
    path: &Path,
    append: bool,
    max_size: u64,
) -> std::io::Result<File> {
    if append {
        if max_size > 0 && std::fs::metadata(path).is_ok_and(|m| m.len() > max_size) {
            let _ = std::fs::remove_file(path);
        }
        OpenOptions::new().create(true).append(true).open(path)
    } else {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)
    }
}

/// Path and max size of the stderr log for spawned commands, stored by
/// `init_logger`. Unset when spawned commands keep the terminal's stderr (`-v`).
static COMMAND_LOG_CONFIG: Mutex<Option<(PathBuf, u64)>> = Mutex::new(None);

static COMMAND_LOG: OnceLock<Option<File>> = OnceLock::new();

/// Configure the path and byte limit for the spawned-command stderr log.
pub fn init_command_log(
    path: PathBuf,
    max_size: u64,
) {
    *COMMAND_LOG_CONFIG.lock().unwrap() = Some((path, max_size));
}

/// Returns a cloned handle to the command log file, opened once per process
/// in append mode (rotating when over `max_size`), or `None` when the log is
/// not in use.
pub fn command_log_file() -> Option<File> {
    let file = COMMAND_LOG.get_or_init(|| {
        let cfg = COMMAND_LOG_CONFIG.lock().unwrap();
        let (path, max_size) = cfg.as_ref()?;
        match open_log_file(path, true, *max_size) {
            Ok(file) => Some(file),
            Err(e) => {
                log::error!("Failed to open command log {}: {e}", path.display());
                None
            }
        }
    });
    file.as_ref().and_then(|f| f.try_clone().ok())
}

/// Stderr sink for a spawned command: the command log, or `None` when the log
/// is not in use.
pub fn command_log_stderr() -> Option<Stdio> {
    command_log_file().map(Stdio::from)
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
