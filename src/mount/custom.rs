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
    process::{Command, Stdio},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use cba::broc::{CommandExt, tty_or_inherit};

use crate::config::CustomMount;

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

/// Maximum bytes captured per stream (`stdout` / `stderr`) from a foreground
/// custom command. Larger than [`super::MAX_ERROR_CHARS`] bytes so whitespace
/// does not truncate a 4096-char diagnostic prematurely.
const FG_CAPTURE_MAX_BYTES: usize = 32 * 1024;

/// How long [`run_shell_fg`] waits for piped `stdout` / `stderr` readers to
/// reach EOF after the foreground command exits, so a daemonized descendant
/// holding the pipes open cannot hang the UI.
const FG_DRAIN_TIMEOUT: Duration = Duration::from_millis(100);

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

/// Run `cmd` using the user's current shell (`SHELL`). With a `timeout`, a
/// command still running at the deadline is killed and reaped, and reported as
/// a timeout.
pub fn run_shell(
    cmd: &str,
    timeout: Option<Duration>,
) -> Result<String, MountError> {
    let mut child = Command::from_script(cmd, &[])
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
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(extract_process_error(&stderr, &stdout, output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

struct PipeCapture {
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl PipeCapture {
    fn finish(self) -> String {
        let _ = self.done.recv_timeout(FG_DRAIN_TIMEOUT);
        let bytes = self.buf.lock().unwrap_or_else(|p| p.into_inner());
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

fn open_fg_sink(to_stderr: bool) -> Box<dyn std::io::Write + Send> {
    if let Ok(tty) = std::fs::OpenOptions::new().write(true).open("/dev/tty") {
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
    let buf = Arc::new(Mutex::new(Vec::new()));
    let buf_thread = Arc::clone(&buf);
    let (tx, rx) = mpsc::sync_channel(1);

    std::thread::spawn(move || {
        let mut sink = open_fg_sink(to_stderr);
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let _ = sink.write_all(&chunk[..n]);
                    let _ = sink.flush();

                    let mut guard = buf_thread.lock().unwrap_or_else(|p| p.into_inner());
                    if guard.len() < FG_CAPTURE_MAX_BYTES {
                        let take = n.min(FG_CAPTURE_MAX_BYTES - guard.len());
                        guard.extend_from_slice(&chunk[..take]);
                    }
                }
            }
        }
        let _ = tx.send(());
    });

    PipeCapture { buf, done: rx }
}

/// Run `cmd` in the foreground terminal using the user's current shell
/// (`SHELL`), inheriting `/dev/tty` on stdin so interactive prompts (`sudo`,
/// passphrases, etc.) work while teeing stdout/stderr to the terminal and
/// capturing diagnostics on failure.
fn run_shell_fg(cmd: &str) -> Result<(), MountError> {
    let mut child = Command::from_script(cmd, &[])
        .stdin(tty_or_inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| MountError::msg(format!("cannot run `{cmd}`: {err}")))?;

    let stdout_cap = child.stdout.take().map(|r| tee_pipe(r, false));
    let stderr_cap = child.stderr.take().map(|r| tee_pipe(r, true));

    let status = child
        .wait()
        .map_err(|err| MountError::msg(format!("`{cmd}` failed: {err}")))?;

    let stderr = stderr_cap.map(PipeCapture::finish).unwrap_or_default();
    let stdout = stdout_cap.map(PipeCapture::finish).unwrap_or_default();

    if !status.success() {
        return Err(extract_process_error(&stderr, &stdout, status));
    }
    Ok(())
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
        // discovery pass and the pane's heartbeat keep running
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
) -> Result<String, MountError> {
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
    Ok(cmd.clone())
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
    let cfg =
        get_config(name).ok_or_else(|| MountError::msg(format!("no custom mount named {name}")))?;
    let cmd = validate_unmount(name, force)?;

    run_shell_fg(&cmd)?;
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
        let err = run_shell("echo 'probe failed' >&2; exit 3", None).unwrap_err();
        assert_eq!(err.message, "probe failed");
        assert_eq!(err.code, Some(3));
    }

    #[test]
    fn run_shell_fg_captures_stderr_and_exit_code() {
        let err = run_shell_fg("echo 'macOS: Error: disk /dev/disk4s1 not found.' >&2; exit 1")
            .unwrap_err();
        assert_eq!(err.message, "macOS: Error: disk /dev/disk4s1 not found.");
        assert_eq!(err.code, Some(1));
    }
}
