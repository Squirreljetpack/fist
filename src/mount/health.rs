//! Whether a mount can currently be touched, and the cooldown that keeps a
//! dead one from being touched again.
//!
//! A `stat` on a dead network or FUSE mount does not fail, it blocks in the
//! kernel until the server or the mount gives up — which may be never. Probes
//! therefore run on their own OS threads and are abandoned at a timeout; the
//! abandoned thread is recorded here as *stuck*, and the mount is quarantined
//! for [`MOUNT_COOLDOWN`] so no second thread is piled onto the first. The same
//! record answers a UI asking whether a mount is unresponsive, and a remount or
//! an unmount lifts it immediately through [`clear`].

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// How long a mount stays quarantined after a probe on it timed out.
const MOUNT_COOLDOWN: Duration = Duration::from_secs(15);

/// The quarantine of one mount: until when it is left alone, and the probes
/// that timed out on it and have not yet returned from the kernel.
struct MountCooldown {
    dead_until: Instant,
    stuck: Vec<Arc<AtomicBool>>,
}

/// Quarantined mounts, by mount point.
static GUARD: LazyLock<Mutex<HashMap<PathBuf, MountCooldown>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock() -> MutexGuard<'static, HashMap<PathBuf, MountCooldown>> {
    GUARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether `mount` is currently quarantined: in cooldown, or holding a probe
/// that is still stuck in the kernel. A probe on it must be skipped rather
/// than started, and the mounts pane shows it as unresponsive.
pub fn is_blocked(mount: &Path) -> bool {
    let mut guard = lock();
    let Some(state) = guard.get_mut(mount) else {
        return false;
    };
    // A flag that has been cleared means its thread came back out of the
    // kernel, so it no longer blocks the mount.
    state.stuck.retain(|stuck| stuck.load(Ordering::Acquire));
    if !state.stuck.is_empty() || Instant::now() < state.dead_until {
        return true;
    }
    guard.remove(mount);
    false
}

/// Remaining quarantine cooldown for `mount`, if it is currently blocked.
/// Returns `Some(Duration::ZERO)` when the timed cooldown has expired but an
/// abandoned probe thread is still stuck in the kernel.
pub fn remaining_cooldown(mount: &Path) -> Option<Duration> {
    let mut guard = lock();
    let state = guard.get_mut(mount)?;
    state.stuck.retain(|stuck| stuck.load(Ordering::Acquire));
    let now = Instant::now();
    if !state.stuck.is_empty() || now < state.dead_until {
        return Some(state.dead_until.saturating_duration_since(now));
    }
    guard.remove(mount);
    None
}

/// Record that a probe on `mount` timed out, with `stuck` set until the
/// abandoned thread returns. Starts a fresh [`MOUNT_COOLDOWN`].
pub fn mark_timed_out(
    mount: &Path,
    stuck: Arc<AtomicBool>,
) {
    {
        let mut guard = lock();
        let dead_until = Instant::now() + MOUNT_COOLDOWN;
        let state = guard
            .entry(mount.to_path_buf())
            .or_insert_with(|| MountCooldown {
                dead_until,
                stuck: Vec::new(),
            });
        state.dead_until = dead_until;
        state.stuck.retain(|stuck| stuck.load(Ordering::Acquire));
        state.stuck.push(stuck);
    }
    // an open mounts pane shows the quarantined mount as unresponsive right
    // away, without waiting out the discovery cadence
    super::discovery::reload_if_active();
}

/// Forget everything recorded for `mount`, so a remount or unmount is probed
/// without waiting out the cooldown.
pub fn clear(mount: &Path) {
    lock().remove(mount);
}
