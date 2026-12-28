//! Config-defined mounts: a `target` command that prints the mount point, plus
//! `mount` and `unmount` commands.
//!
//! Custom mounts are the one strategy whose liveness is command-based and
//! therefore stored: [`probe_all`] runs each `target` command off-thread (from
//! the discovery pass) and stores the resolved target on the registry row. The
//! row is name-keyed and survives every state, so a configured mount is always
//! listed — inactive before its first probe, and retryable after a failure.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use cba::broc::{TTY_OUT, tty_in_or_inherit};
use matchmaker::tui::TtyMode;

use crate::{config::CustomMount, utils::command::command_from_script};

use super::{
    MountError, MountRegistry, MountRow, MountStatus, MountTable, discovery, extract_process_error,
    health, sys,
};

/// The configured custom mounts, by name.
static CUSTOMS: LazyLock<Mutex<HashMap<String, CustomMount>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock_customs() -> MutexGuard<'static, HashMap<String, CustomMount>> {
    CUSTOMS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// How long a `target` command may run before it is killed: a hung probe must
/// not stall the discovery pass.
const TARGET_TIMEOUT: Duration = Duration::from_secs(2);

/// How often a timed probe checks whether its command has exited.
const TIMEOUT_POLL: Duration = Duration::from_millis(20);

/// How long the one `exists` check on a target under a non-local mount may
/// block in the kernel before the mount is quarantined.
const EXISTS_PROBE_TIMEOUT: Duration = Duration::from_millis(1200);

/// Read chunk and capture limit for each foreground stream. A full chunk is
/// enough for a diagnostic; extra output (much of it whitespace) is discarded.
const FG_CAPTURE_BYTES: usize = 4096;

/// Install the configured custom mounts and register one row per entry, in
/// alphabetical order, in the state before the first probe (`Inactive`).
pub fn init(custom: &HashMap<String, CustomMount>) {
    {
        let mut store = lock_customs();
        store.clear();
        store.extend(custom.iter().map(|(name, cfg)| (name.clone(), cfg.clone())));
    }

    let mut names: Vec<&String> = custom.keys().collect();
    names.sort();
    for name in names {
        MountRegistry::register(MountRow::custom(name));
    }
}

/// The configuration of the custom mount `name`.
pub fn get_config(name: &str) -> Option<CustomMount> {
    lock_customs().get(name).cloned()
}

/// Run `cmd` using `misc.noninteractive_shell` (falling back to `SHELL`). With
/// a `timeout`, a command still running at the deadline is killed and reaped,
/// and reported as a timeout.
pub fn run_shell(
    cmd: &str,
    timeout: Option<Duration>,
) -> Result<String, MountError> {
    let mut child = command_from_script(cmd, false)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| MountError::msg(format!("cannot run `{cmd}`: {err}")))?;

    if let Some(timeout) = timeout {
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {}
                Err(err) => return Err(MountError::msg(format!("`{cmd}` failed: {err}"))),
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(MountError::msg("timed out"));
            }
            std::thread::sleep(TIMEOUT_POLL);
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|err| MountError::msg(format!("`{cmd}` failed: {err}")))?;
    if !output.status.success() {
        return Err(super::output_error(&output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

struct PipeCapture(std::thread::JoinHandle<Vec<u8>>);

impl PipeCapture {
    fn finish(self) -> String {
        let bytes = self.0.join().unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

fn open_fg_sink(to_stderr: bool) -> Box<dyn std::io::Write + Send> {
    if let Some(tty) = TTY_OUT.as_ref().and_then(|tty| tty.try_clone().ok()) {
        return Box::new(tty);
    }
    if to_stderr {
        Box::new(std::io::stderr())
    } else {
        Box::new(std::io::stdout())
    }
}

fn tee_pipe(
    mut reader: impl std::io::Read + Send + 'static,
    to_stderr: bool,
) -> PipeCapture {
    PipeCapture(std::thread::spawn(move || {
        let mut sink = open_fg_sink(to_stderr);
        let mut buf = Vec::new();
        let mut chunk = [0u8; FG_CAPTURE_BYTES];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let _ = sink.write_all(&chunk[..n]);
                    let _ = sink.flush();

                    if buf.len() < FG_CAPTURE_BYTES {
                        let take = n.min(FG_CAPTURE_BYTES - buf.len());
                        buf.extend_from_slice(&chunk[..take]);
                    }
                }
            }
        }
        buf
    }))
}

/// Run `cmd` in the foreground terminal using the configured custom shell
/// (`misc.shell`, falling back to `SHELL`), inheriting the controlling terminal
/// on stdin so interactive prompts (`sudo`, passphrases, etc.) work while
/// teeing stdout/stderr to the terminal and capturing diagnostics on failure.
fn run_shell_fg(cmd: &str) -> Result<(), MountError> {
    let result = (|| {
        let mut child = command_from_script(cmd, true)
            .stdin(tty_in_or_inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| MountError::msg(format!("cannot run `{cmd}`: {err}")))?;

        let stdout_cap = tee_pipe(child.stdout.take().expect("stdout is piped"), false);
        let stderr_cap = tee_pipe(child.stderr.take().expect("stderr is piped"), true);

        let status = child
            .wait()
            .map_err(|err| MountError::msg(format!("`{cmd}` failed: {err}")))?;

        let stderr = stderr_cap.finish();
        let stdout = stdout_cap.finish();

        if !status.success() {
            return Err(extract_process_error(&stderr, &stdout, status));
        }
        Ok(())
    })();
    TtyMode::restore();
    result
}

/// Resolve the mount point of the custom mount `name`: its `target` command's
/// stdout, or nothing when it is inactive.
///
/// A path that *is* a mount point is live without any stat at all, and a stat
/// on a non-local mount is bounded and quarantines the mount on timeout — that
/// stat is what hangs.
pub fn probe_target(
    name: &str,
    cfg: &CustomMount,
    table: &MountTable,
) -> (Option<PathBuf>, MountStatus) {
    if cfg.target.trim().is_empty() {
        return (None, MountStatus::Success);
    }

    let Ok(output) = run_shell(&cfg.target, Some(TARGET_TIMEOUT)) else {
        return (None, MountStatus::Success);
    };
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return (None, MountStatus::Success);
    }

    let path = PathBuf::from(trimmed);
    if table.contains_mount_point(&path) {
        return (Some(path), MountStatus::Success);
    }

    let status = match table.non_local_mount(&path) {
        // the mount is quarantined: derive `Unresponsive` from the health
        // record instead of blocking in the kernel
        Some(mount) if health::is_blocked(mount) => MountStatus::Success,
        // a dead non-local mount does not fail a `stat`, it blocks in the
        // kernel: bound the check and quarantine the mount on timeout, so the
        // discovery pass and the view's heartbeat keep running
        Some(mount) => match exists_on_non_local(&path, mount) {
            Some(true) => MountStatus::Success,
            Some(false) => MountStatus::Failed,
            // the timeout quarantined the mount: `Unresponsive` is derived
            // from the health record
            None => MountStatus::Success,
        },
        None => {
            if path.exists() {
                MountStatus::Success
            } else {
                log::warn!(
                    "custom mount {name}: target {} does not exist",
                    path.display()
                );
                MountStatus::Failed
            }
        }
    };
    (Some(path), status)
}

/// Probe every configured custom mount and store the resolved target on its
/// row. Returns every target a custom mount owns — the probed ones and the one
/// an in-flight mount already resolved — so discovery can leave the network
/// mounts below them alone.
pub fn probe_all(table: &MountTable) -> Vec<PathBuf> {
    let mut configs: Vec<(String, CustomMount)> = lock_customs()
        .iter()
        .map(|(name, cfg)| (name.clone(), cfg.clone()))
        .collect();
    configs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut resolved = Vec::new();
    for (name, cfg) in configs {
        let Some(row) = MountRegistry::custom_row(&name) else {
            continue;
        };
        let (dest, status) = probe_target(&name, &cfg, table);
        // keep a failed mount attempt red until the target comes up or is retried
        if dest.is_none()
            && status == MountStatus::Success
            && row.status == MountStatus::Failed
            && row.last_error.is_some()
        {
            continue;
        }
        let fs_type = dest.as_deref().and_then(|d| table.fstype_of(d));
        if let Some(dest) = &dest {
            resolved.push(dest.clone());
        }
        MountRegistry::update_custom(&name, dest, status, fs_type);
    }
    resolved
}

/// Validate that custom mount `name` has a configured `mount` command.
pub fn validate_mount(name: &str) -> Result<CustomMount, MountError> {
    let cfg =
        get_config(name).ok_or_else(|| MountError::msg(format!("no custom mount named {name}")))?;
    if cfg.mount.trim().is_empty() {
        return Err(MountError::msg(format!(
            "no mount command configured for {name}"
        )));
    }
    Ok(cfg)
}

/// Run the custom mount's `mount` command in the foreground terminal and
/// resolve its target cleanly afterward.
pub fn mount_fg(
    id: u64,
    name: &str,
) -> Result<(), MountError> {
    let cfg = validate_mount(name)?;
    match run_shell_fg(&cfg.mount) {
        Ok(()) => {
            sys::invalidate_mount_table();
            let table = sys::MountTable::load();
            let (dest, status) = probe_target(name, &cfg, &table);
            let fs_type = dest.as_deref().and_then(|d| table.fstype_of(d));
            if let Some(dest) = dest.as_deref() {
                health::clear(dest);
            }
            MountRegistry::finish_custom_mount(name, dest, status, fs_type, cfg.cleanup);
            discovery::reload_if_active();
            Ok(())
        }
        Err(err) => {
            MountRegistry::fail_custom(id, err.clone());
            discovery::reload_if_active();
            Err(err)
        }
    }
}

/// Validate that custom mount `name` has the command required for `unmount`
/// (`force_unmount` when `force` is true, `unmount` otherwise).
pub fn validate_unmount(
    name: &str,
    force: bool,
) -> Result<CustomMount, MountError> {
    let cfg =
        get_config(name).ok_or_else(|| MountError::msg(format!("no custom mount named {name}")))?;
    let cmd = if force {
        &cfg.force_unmount
    } else {
        &cfg.unmount
    };
    if cmd.trim().is_empty() {
        return Err(MountError::msg(if force {
            format!("force unmount is not supported for {name}")
        } else {
            format!("no unmount command configured for {name}")
        }));
    }
    Ok(cfg)
}

/// Run the custom mount's `unmount` (or `force_unmount` when `force` is true)
/// command in the foreground terminal and re-resolve its target.
pub fn unmount(
    name: &str,
    dest: Option<&Path>,
    force: bool,
) -> Result<bool, MountError> {
    let Some(dest) = dest else {
        return Ok(false);
    };
    let cfg = validate_unmount(name, force)?;
    let cmd = if force {
        &cfg.force_unmount
    } else {
        &cfg.unmount
    };

    run_shell_fg(cmd)?;
    sys::invalidate_mount_table();
    health::clear(dest);

    let table = sys::MountTable::load();
    let (resolved, status) = probe_target(name, &cfg, &table);
    let fs_type = resolved.as_deref().and_then(|d| table.fstype_of(d));
    MountRegistry::update_custom(name, resolved, status, fs_type);
    Ok(true)
}

/// Whether `path` exists, when it lives under the non-local `mount`: the
/// check runs on a throwaway thread with a deadline, because a dead
/// non-local mount blocks in the kernel rather than failing. `None` when it
/// timed out — the mount is quarantined by then ([`health::mark_timed_out`]),
/// so the caller answers from the health record instead.
fn exists_on_non_local(
    path: &Path,
    mount: &Path,
) -> Option<bool> {
    let (tx, rx) = mpsc::sync_channel(1);
    let stuck = Arc::new(AtomicBool::new(true));
    let stuck_thread = Arc::clone(&stuck);
    let owned = path.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("custom-target-exists".into())
        .spawn(move || {
            let exists = owned.exists();
            stuck_thread.store(false, Ordering::Release);
            let _ = tx.send(exists);
        });

    let deadline = Instant::now() + EXISTS_PROBE_TIMEOUT;
    loop {
        let step = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(step) {
            Ok(exists) => return Some(exists),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Some(false),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if Instant::now() >= deadline {
                    health::mark_timed_out(mount, stuck);
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_shell_captures_stderr_and_exit_code() {
        // The shell is whatever `SHELL` resolved to: cmd needs `1>&2`,
        // PowerShell gets no such redirection operator and writes to the
        // error stream directly. `-Command` is PowerShell's script flag.
        #[cfg(windows)]
        let script = if cba::broc::current_shell() != "cmd.exe" {
            "[Console]::Error.WriteLine('probe failed'); exit 3"
        } else {
            "echo probe failed 1>&2 & exit 3"
        };
        #[cfg(unix)]
        let script = "echo 'probe failed' >&2; exit 3";

        let err = run_shell(script, None).unwrap_err();
        assert_eq!(err.message, "probe failed");
        assert_eq!(err.code, Some(3));
    }

    #[cfg(unix)]
    #[test]
    fn run_shell_fg_captures_stderr_and_exit_code() {
        let err = run_shell_fg("echo 'macOS: Error: disk /dev/disk4s1 not found.' >&2; exit 1")
            .unwrap_err();
        assert_eq!(err.message, "macOS: Error: disk /dev/disk4s1 not found.");
        assert_eq!(err.code, Some(1));
    }
}
