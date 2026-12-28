//! Making files mountable as navigable directories.
//!
//! [`MountRegistry`] is a plain store of [`MountRow`]s: every destination this
//! process materialized, every mount it adopted from the kernel tables, and
//! every configured [`MountStrategy::Custom`] mount. Rows are never pruned at
//! read time — a row whose destination is gone is the retry affordance — and
//! its [`MountState`] is derived per read from the kernel mount table.
//!
//! [`flight`] owns the in-flight lifecycle ([`MountStatus::Pending`]): a submit
//! begins a row, the completion site replaces or fails it, and the registry
//! never learns about a transition itself. [`discovery`] runs the periodic
//! adoption pass and the custom-mount target probes.
//!
//! Strategies:
//!
//! - [`MountStrategy::Dmg`] attaches a disk image through the platform
//!   backend (udisks on Linux, hdiutil on macOS); a filesystem appears at its
//!   mount point all at once, so there is nothing to navigate into until the
//!   attach has finished.
//! - [`MountStrategy::Extract`] unpacks an archive into a free-named
//!   directory under the per-process extraction root; the directory fills in
//!   entry by entry, which the watcher surfaces live.
//! - [`MountStrategy::External`] is a removable or hotplug-bus external volume
//!   (USB stick, external USB/Thunderbolt HDD/SSD, SD card, or LUKS mapping
//!   backed by one) mounted on the system: adopted by discovery, remounted by
//!   device node. A filesystem the platform reports as mountable but that no
//!   mount owns is a destination-less row of the same strategy; udisks2 reports
//!   every filesystem the desktop lists (internal disks included), macOS
//!   `diskutil` only external disks.
//! - [`MountStrategy::Remote`] is a network filesystem: adopted by discovery,
//!   and its liveness is answered by [`health`] instead of a blocking stat.
//! - [`MountStrategy::Custom`] is a config-defined mount whose target, mount
//!   and unmount are shell commands.
//!
//! Only [`MountStrategy::Dmg`] and [`MountStrategy::Extract`] are detected from
//! a file: the rest are config- or discovery-driven.
//!
//! Execution model: strategies where [`MountStrategy::yields_tui`] is `false`
//! (`Dmg`, `Extract`, `External`, `Remote`) run mount/unmount work in
//! background tasks with closed stdin so they never touch `/dev/tty`. Only
//! [`MountStrategy::Custom`] yields the TUI (`ExecutionMode::CustomMount`) so
//! user-supplied shell commands can prompt interactively (`sudo`, passphrases,
//! 2FA).

#[cfg(any(target_os = "macos", test))]
mod hdiutil;
#[cfg(not(target_os = "macos"))]
mod udisks;

#[cfg(target_os = "macos")]
use self::hdiutil as backend;
#[cfg(not(target_os = "macos"))]
use self::udisks as backend;

pub mod custom;
pub mod discovery;
mod dmg;
pub mod flight;
pub mod health;
mod registry;
pub mod sys;

use self::registry::REGISTRY;
pub use registry::MountRegistry;

pub use sys::{MountTable, SystemMount};

use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};

use cba::bath::PathExt;

use crate::abspath::AbsPath;

/// Whether `path` names a disk image the platform's [`MountStrategy::Dmg`]
/// backend accepts. `hdiutil` also mounts `.dmg`; UDisks on Linux does not.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn is_image_extension(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    const EXTENSIONS: [&str; 6] = ["dmg", "iso", "img", "image", "cdr", "toast"];
    #[cfg(target_os = "linux")]
    const EXTENSIONS: [&str; 5] = ["iso", "img", "image", "cdr", "toast"];

    path.extension().is_some_and(|ext| {
        EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// How a file is made navigable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountStrategy {
    /// A disk image attached by the platform backend.
    Dmg,
    /// An archive extracted into the per-process extraction root.
    Extract,
    /// A mounted volume of a removable disk, or an unmounted filesystem the
    /// platform reports as mountable: every non-ignored filesystem on Linux,
    /// external disks on macOS.
    External,
    /// A mounted network filesystem.
    Remote,
    /// A mount configured as shell commands.
    Custom,
}

impl MountStrategy {
    /// Whether mounting and unmounting this strategy must yield the TUI so the
    /// underlying command can interact with `/dev/tty` (`sudo`, passphrases,
    /// etc.). All other strategies run in background tasks with closed stdin.
    pub const fn yields_tui(self) -> bool {
        matches!(self, Self::Custom)
    }

    /// The strategy that handles `path` when advancing into it, if any.
    /// `External`, `Remote` and `Custom` mounts are never auto-detected: they
    /// are adopted by discovery or registered from configuration.
    pub fn detect(path: &Path) -> Option<Self> {
        if crate::unzip::supported(path) {
            Some(Self::Extract)
        } else if dmg::supported(path) {
            Some(Self::Dmg)
        } else {
            None
        }
    }

    /// Make `source` navigable. `Ok(Some(dest))` is the directory to enter
    /// right away; `Ok(None)` means the mount is being prepared or has several
    /// destinations to choose from; `Err` carries the strategy's own failure
    /// message.
    pub fn mount(
        self,
        source: &AbsPath,
    ) -> Result<Option<AbsPath>, MountError> {
        match self {
            Self::Dmg => dmg::mount(source),
            Self::Extract => crate::unzip::mount(source),
            Self::External | Self::Remote | Self::Custom => Err(MountError::msg(
                "this mount is not entered by advancing into a file",
            )),
        }
    }

    /// Undo the materialization of a row: `force` picks the strategy's
    /// aggressive variant. Returns whether there was anything to undo.
    pub fn unmount_row_with(
        self,
        dest: Option<&Path>,
        source: &Path,
        name: &str,
        force: bool,
    ) -> Result<bool, MountError> {
        match self {
            Self::Dmg => backend::detach_row(dest, source, force),
            Self::Extract => crate::unzip::unmount(dest, source, force),
            Self::External => match dest {
                Some(dest) => backend::unmount_external(dest, force),
                None => Ok(false),
            },
            Self::Remote => match dest {
                Some(dest) => backend::unmount_remote(dest, force),
                None => Ok(false),
            },
            Self::Custom => custom::unmount(name, dest, force),
        }
    }
}

/// Maximum number of Unicode scalar values kept in a [`MountError::message`].
pub const MAX_ERROR_CHARS: usize = 4096;

/// Failure diagnostic captured from a mount, extraction, or unmount attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountError {
    /// Human-readable error text (truncated to [`MAX_ERROR_CHARS`]).
    pub message: String,
    /// Subprocess exit code when the failure came from a non-zero exit status.
    pub code: Option<i32>,
}

impl MountError {
    /// Construct a [`MountError`], truncating `message` to [`MAX_ERROR_CHARS`].
    pub fn new(
        message: impl Into<String>,
        code: Option<i32>,
    ) -> Self {
        Self {
            message: truncate_chars(message.into()),
            code,
        }
    }

    /// Construct a [`MountError`] with no process exit code.
    pub fn msg(message: impl Into<String>) -> Self {
        Self::new(message, None)
    }
}

impl std::fmt::Display for MountError {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        match self.code {
            Some(code) if !self.message.is_empty() => write!(f, "{} (exit {code})", self.message),
            Some(code) => write!(f, "exited with code {code}"),
            None => f.write_str(&self.message),
        }
    }
}

fn truncate_chars(mut s: String) -> String {
    if let Some((idx, _)) = s.char_indices().nth(MAX_ERROR_CHARS - 1) {
        s.truncate(idx);
        s.push('…');
    }
    s
}

/// Build a [`MountError`] from captured subprocess output and exit status.
/// Prefers non-empty `stderr` lines, falling back to `stdout` when `stderr`
/// is empty, and preserves `status.code()`.
pub(super) fn extract_process_error(
    stderr: &str,
    stdout: &str,
    status: std::process::ExitStatus,
) -> MountError {
    fn collect_lines(text: &str) -> Vec<&str> {
        text.lines()
            .filter_map(|line| {
                // Handle carriage-return progress overwrites within a line.
                let last = line.split('\r').rfind(|part| !part.trim().is_empty())?;
                Some(last.trim())
            })
            .collect()
    }

    let mut lines = collect_lines(stderr);
    if lines.is_empty() {
        lines = collect_lines(stdout);
    }

    let message = if lines.is_empty() {
        if status.code().is_some() {
            String::new()
        } else {
            format!("terminated by {status}")
        }
    } else {
        lines.join("\n")
    };

    MountError::new(message, status.code())
}

/// Failure from a completed subprocess, using its captured output.
pub(super) fn output_error(output: &std::process::Output) -> MountError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    extract_process_error(&stderr, &stdout, output.status)
}

/// Whether two paths name the same device node, resolving symlinks so the
/// kernel's name for a mapped device (`/dev/dm-0`) matches what the daemon
/// reports for it (`/dev/mapper/luks-…`).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn same_device(
    a: &Path,
    b: &Path,
) -> bool {
    a == b
        || matches!(
            (a.canonicalize(), b.canonicalize()),
            (Ok(a), Ok(b)) if a == b
        )
}

/// How a mount ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountStatus {
    /// Submitted, completion not landed yet.
    Pending,
    /// The destination is complete (an extraction) / the volumes are up (an
    /// image).
    Success,
    /// The extraction/mount failed; the destination may hold partial contents.
    Failed,
}

/// Display state, computed per read — never stored. `#[repr(u8)]` because the
/// mounts view packs it into an `ItemMeta` field.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountState {
    /// Live and settled.
    Mounted = 1,
    /// The last mount or extraction attempt failed (including an extraction
    /// with a partial directory on disk, or a custom mount whose target path
    /// is missing).
    Failed = 2,
    /// The destination is gone; the row is retryable.
    Inactive = 3,
    /// A mount is in flight.
    Pending = 4,
    /// A network mount that is quarantined: probing it blocks in the kernel.
    Unresponsive = 5,
}

impl MountState {
    /// The state packed into this bit pattern, if it is one.
    pub fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            1 => Some(Self::Mounted),
            2 => Some(Self::Failed),
            3 => Some(Self::Inactive),
            4 => Some(Self::Pending),
            5 => Some(Self::Unresponsive),
            _ => None,
        }
    }

    /// This state as a bit pattern, for packing into `ItemMeta`.
    pub fn as_bits(self) -> u8 {
        self as u8
    }
}

/// A filesystem the platform reports that no mount currently owns: the device
/// it lives on, the label it carries, and its type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmountedVolume {
    pub device: PathBuf,
    pub label: String,
    /// The type the platform reports: `IdType` from udisks2 (`exfat`), the
    /// slice's `Content` from `diskutil` (`Microsoft Basic Data`).
    pub fs_type: String,
}

/// One mount this process knows about: where it came from, how, how it ended,
/// and whether exiting takes it down. Rows are session history — a row whose
/// destination is gone stays, so it can be retried or unmounted.
#[derive(Debug, Clone, PartialEq)]
pub struct MountRow {
    /// Stable identity within the session, for row actions.
    pub id: u64,
    /// The file/device/share that was mounted (canonical when it could be
    /// resolved).
    pub source: PathBuf,
    /// The directory it is mounted at; `None` while unmounted (`Custom`) or
    /// while an image attach is still in flight.
    pub dest: Option<PathBuf>,
    /// The configured name of a [`MountStrategy::Custom`] mount, or the display
    /// label of an unmounted device row.
    pub name: String,
    pub strategy: MountStrategy,
    pub status: MountStatus,
    /// Filesystem type when known from the kernel mount table (e.g. `iso9660`,
    /// `exfat`, `fuse.sshfs`, `nfs4`); empty for extractions or before the
    /// mount has landed.
    pub fs_type: String,
    /// Diagnostic from the most recent failed mount, extraction, or unmount
    /// attempt; `None` when healthy.
    pub last_error: Option<MountError>,
    /// Whether this process materialized the destination, as opposed to
    /// adopting a mount someone else made. Authorship is tracked separately
    /// from [`Self::cleanup`] because the exit policy is per entry: an adopted
    /// mount can be claimed, and a mount of our own can be left alone.
    pub ours: bool,
    /// Whether [`shutdown`] undoes this row.
    pub cleanup: bool,
}

/// Source of [`MountRow::id`].
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

impl MountRow {
    /// An image this process attached: ours to detach on exit.
    pub fn attached(
        source: PathBuf,
        dest: PathBuf,
    ) -> Self {
        Self {
            id: next_id(),
            source,
            dest: Some(dest),
            name: String::new(),
            strategy: MountStrategy::Dmg,
            status: MountStatus::Success,
            fs_type: String::new(),
            last_error: None,
            ours: true,
            cleanup: true,
        }
    }

    /// An image that was already attached when the advance saw it: navigable,
    /// but someone else's to unmount.
    pub fn adopted(
        source: PathBuf,
        dest: PathBuf,
    ) -> Self {
        Self {
            ours: false,
            cleanup: false,
            ..Self::attached(source, dest)
        }
    }

    /// An extraction this process made: a preview under the per-process root,
    /// or a destination the user chose through the extract menu.
    pub fn extraction(
        source: PathBuf,
        dest: PathBuf,
        status: MountStatus,
    ) -> Self {
        Self {
            id: next_id(),
            source,
            dest: Some(dest),
            name: String::new(),
            strategy: MountStrategy::Extract,
            status,
            fs_type: String::new(),
            last_error: None,
            ours: true,
            cleanup: false,
        }
    }

    /// A volume of a removable external disk, identified by its device node.
    pub fn external(
        device: PathBuf,
        dest: PathBuf,
    ) -> Self {
        Self {
            id: next_id(),
            source: device,
            dest: Some(dest),
            name: String::new(),
            strategy: MountStrategy::External,
            status: MountStatus::Success,
            fs_type: String::new(),
            last_error: None,
            ours: false,
            cleanup: false,
        }
    }

    /// A volume the platform reports as unmounted: mountable by device, named
    /// for display, with no destination until it is mounted.
    pub fn external_device(
        device: PathBuf,
        label: String,
    ) -> Self {
        Self {
            id: next_id(),
            source: device,
            dest: None,
            name: label,
            strategy: MountStrategy::External,
            status: MountStatus::Success,
            fs_type: String::new(),
            last_error: None,
            ours: false,
            cleanup: false,
        }
    }

    /// A mounted network filesystem.
    pub fn remote(
        source: PathBuf,
        dest: PathBuf,
    ) -> Self {
        Self {
            id: next_id(),
            source,
            dest: Some(dest),
            name: String::new(),
            strategy: MountStrategy::Remote,
            status: MountStatus::Success,
            fs_type: String::new(),
            last_error: None,
            ours: false,
            cleanup: false,
        }
    }

    /// A configured custom mount, before its target has been resolved.
    pub fn custom(name: &str) -> Self {
        Self {
            id: next_id(),
            source: PathBuf::new(),
            dest: None,
            name: name.to_string(),
            strategy: MountStrategy::Custom,
            status: MountStatus::Success,
            fs_type: String::new(),
            last_error: None,
            ours: false,
            cleanup: false,
        }
    }

    /// An image attach that has been submitted but not landed: the mount
    /// points are the backend's choice, so there is no destination yet.
    pub fn pending_dmg(source: PathBuf) -> Self {
        Self {
            id: next_id(),
            source,
            dest: None,
            name: String::new(),
            strategy: MountStrategy::Dmg,
            status: MountStatus::Pending,
            fs_type: String::new(),
            last_error: None,
            ours: false,
            cleanup: false,
        }
    }

    /// An extraction that has been submitted; `dest` is the reserved workdir.
    pub fn pending_extract(
        source: PathBuf,
        dest: PathBuf,
    ) -> Self {
        Self {
            id: next_id(),
            source,
            dest: Some(dest),
            name: String::new(),
            strategy: MountStrategy::Extract,
            status: MountStatus::Pending,
            fs_type: String::new(),
            last_error: None,
            ours: true,
            cleanup: false,
        }
    }

    /// An external-volume mount that has been submitted but not landed.
    /// Begin a drive mount: `name` is the label the row keeps until it has a
    /// destination of its own.
    pub fn pending_external(
        device: PathBuf,
        name: String,
    ) -> Self {
        Self {
            id: next_id(),
            source: device,
            dest: None,
            name,
            strategy: MountStrategy::External,
            status: MountStatus::Pending,
            fs_type: String::new(),
            last_error: None,
            ours: false,
            cleanup: false,
        }
    }

    /// Attach a known filesystem type to this row.
    pub fn with_fs_type(
        mut self,
        fs_type: impl Into<String>,
    ) -> Self {
        self.fs_type = fs_type.into();
        self
    }

    /// Attach a failure diagnostic to this row.
    pub fn with_error(
        mut self,
        error: Option<MountError>,
    ) -> Self {
        self.last_error = error;
        self
    }

    /// The display state of this row against a mount table snapshot.
    pub fn state_with(
        &self,
        table: &MountTable,
    ) -> MountState {
        if self.status == MountStatus::Pending {
            return MountState::Pending;
        }
        if self.status == MountStatus::Failed {
            return MountState::Failed;
        }

        match self.strategy {
            MountStrategy::Custom => {
                let Some(dest) = &self.dest else {
                    return MountState::Inactive;
                };
                // the target may live on a quarantined network mount: its
                // state comes from the health record, not from a stat
                if health::is_blocked(dest)
                    || table.non_local_mount(dest).is_some_and(health::is_blocked)
                {
                    MountState::Unresponsive
                } else {
                    MountState::Mounted
                }
            }
            MountStrategy::Extract => {
                if self.dest.as_deref().is_some_and(crate::unzip::is_live) {
                    MountState::Mounted
                } else {
                    MountState::Inactive
                }
            }
            MountStrategy::Dmg | MountStrategy::External | MountStrategy::Remote => {
                let live = self
                    .dest
                    .as_deref()
                    .is_some_and(|dest| table.contains_mount_point(dest));
                if !live {
                    return MountState::Inactive;
                }
                if self.strategy == MountStrategy::Remote
                    && self.dest.as_deref().is_some_and(health::is_blocked)
                {
                    MountState::Unresponsive
                } else {
                    MountState::Mounted
                }
            }
        }
    }

    /// The display state of this row, against the cached mount table.
    pub fn state(&self) -> MountState {
        self.state_with(&sys::cached_mount_table())
    }

    /// Whether the destination exists on disk or in the mount table (including
    /// a quarantined remote mount or an extraction that failed partway with a
    /// partial workdir).
    pub fn is_live_with(
        &self,
        table: &MountTable,
    ) -> bool {
        if self.status == MountStatus::Pending {
            return false;
        }
        match self.strategy {
            MountStrategy::Custom => self.status == MountStatus::Success && self.dest.is_some(),
            MountStrategy::Extract => self.dest.as_deref().is_some_and(crate::unzip::is_live),
            MountStrategy::Dmg | MountStrategy::External | MountStrategy::Remote => self
                .dest
                .as_deref()
                .is_some_and(|dest| table.contains_mount_point(dest)),
        }
    }

    /// Whether the destination is usable, against the cached mount table.
    pub fn is_live(&self) -> bool {
        self.is_live_with(&sys::cached_mount_table())
    }
}

/// The mount point `path` lies in, when this process knows a live mount there.
/// `External`, `Remote` and `Custom` rows qualify: an explicit unmount is the
/// user's call, only detaching on exit is limited to our own attaches.
pub fn unmountable(path: &Path) -> Option<PathBuf> {
    let table = sys::cached_mount_table();
    let destinations: Vec<PathBuf> = lock(&REGISTRY)
        .iter()
        .filter(|row| {
            matches!(
                row.strategy,
                MountStrategy::Dmg
                    | MountStrategy::External
                    | MountStrategy::Remote
                    | MountStrategy::Custom
            )
        })
        .filter(|row| row.is_live_with(&table))
        .filter_map(|row| row.dest.clone())
        .collect();

    // walk up without stat'ing: a dead network mount must not hang the menu
    let mut current = Some(path);
    while let Some(dir) = current {
        if destinations.iter().any(|dest| dest == dir) {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
}

/// Unmount the volume mounted at `mount_point`, keeping its registry row: it
/// flips to inactive, and its history stays available for a retry.
pub fn unmount(mount_point: &Path) -> Result<bool, MountError> {
    let row = lock(&REGISTRY)
        .iter()
        .rev()
        .find(|row| row.dest.as_deref() == Some(mount_point))
        .cloned();

    let unmounted = match row {
        Some(row) => {
            row.strategy
                .unmount_row_with(row.dest.as_deref(), &row.source, &row.name, false)?
        }
        None => MountStrategy::Dmg.unmount_row_with(Some(mount_point), Path::new(""), "", false)?,
    };

    sys::invalidate_mount_table();
    health::clear(mount_point);
    Ok(unmounted)
}

/// Outcome of [`unmount_row`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnmountOutcome {
    /// Detached, cancelled, or cleaned up a live/pending mount; the row stays
    /// as session history.
    Unmounted,
    /// Removed a dead (`Inactive`) row from the registry (reclaiming any stuck
    /// loop device first on a forced `Dmg` removal).
    Removed,
    /// Nothing was mounted or removable (e.g. an inactive configured custom mount).
    Nothing,
}

/// Unmount the row `id`: graceful (`Trash`) or forced (`Delete`).
///
/// - A live row is unmounted and stays in the registry as `Inactive`.
/// - A pending extraction is cancelled (other pending mounts return an error).
/// - A dead (`Inactive`) row is removed from the registry (for forced `Dmg`,
///   reclaiming any stuck loop device by source first). Configured `Custom`
///   rows are kept so they remain mountable for the session.
pub fn unmount_row(
    id: u64,
    force: bool,
) -> Result<UnmountOutcome, MountError> {
    let row =
        MountRegistry::get(id).ok_or_else(|| MountError::msg("mount is no longer registered"))?;

    if row.status == MountStatus::Pending {
        if row.strategy != MountStrategy::Extract {
            return Err(MountError::msg("mount is still in progress"));
        }
        // Cancel only: removal while the extractor is still unwinding races
        // the worker thread. Once cancelled, a follow-up unmount removes the
        // preview tree cleanly.
        return Ok(if crate::unzip::cancel(&row.source) {
            UnmountOutcome::Unmounted
        } else {
            UnmountOutcome::Nothing
        });
    }

    if row.strategy == MountStrategy::Custom {
        if row.dest.is_none() {
            return Ok(UnmountOutcome::Nothing);
        }
    } else if !row.is_live() {
        if force && row.strategy == MountStrategy::Dmg {
            if let Err(err) =
                row.strategy
                    .unmount_row_with(row.dest.as_deref(), &row.source, &row.name, true)
            {
                MountRegistry::set_error(id, Some(err.clone()));
                return Err(err);
            }
        }
        MountRegistry::remove(id);
        sys::invalidate_mount_table();
        if let Some(dest) = row.dest.as_deref() {
            health::clear(dest);
        }
        return Ok(UnmountOutcome::Removed);
    }

    let result = row
        .strategy
        .unmount_row_with(row.dest.as_deref(), &row.source, &row.name, force);
    match &result {
        Ok(true) if row.strategy == MountStrategy::Custom => MountRegistry::set_error(id, None),
        Ok(true) => MountRegistry::clear_failure(id),
        Err(err) => MountRegistry::set_error(id, Some(err.clone())),
        Ok(false) => {}
    }
    let unmounted = result?;
    sys::invalidate_mount_table();
    if let Some(dest) = row.dest.as_deref() {
        health::clear(dest);
    }
    Ok(if unmounted {
        UnmountOutcome::Unmounted
    } else {
        UnmountOutcome::Nothing
    })
}

/// Retry the mount of the row `id` without navigating anywhere: the view's
/// refresh shows the outcome.
///
/// For strategies where [`MountStrategy::yields_tui`] is `true` (`Custom`),
/// callers running inside the active TUI must dispatch through the foreground
/// yield path (`ExecutionMode::CustomMount`) rather than calling this from the
/// render loop or a background task.
pub fn remount_row(id: u64) -> Result<(), MountError> {
    let row =
        MountRegistry::get(id).ok_or_else(|| MountError::msg("mount is no longer registered"))?;
    match row.strategy {
        MountStrategy::Dmg => dmg::remount(&row.source),
        MountStrategy::Extract => crate::unzip::remount(&row.source),
        MountStrategy::External => dmg::mount_external_async(&row.source, &row.name),
        MountStrategy::Custom => custom::mount_fg(id, &row.name),
        MountStrategy::Remote => Err(MountError::msg(
            "cannot remount discovered remote volume automatically",
        )),
    }
}

/// Undo every mount flagged `cleanup`, synchronously. Runs on the shutdown
/// path next to [`crate::unzip::shutdown`], once background work has stopped.
pub fn shutdown() {
    let table = MountTable::load();
    // out of the registry first: detaching spawns helper processes and removes
    // directories, which must not happen while the registry lock is held
    let rows = std::mem::take(&mut *lock(&REGISTRY));
    for row in rows {
        // an in-flight mount has nothing settled to undo, and one detach per
        // image is enough: the attachers act on the device, so the remaining
        // points of a multi-volume image are gone with the first, and an
        // externally ejected one has nothing left to detach
        if !row.cleanup || row.status == MountStatus::Pending || !row.is_live_with(&table) {
            continue;
        }
        if let Err(err) =
            row.strategy
                .unmount_row_with(row.dest.as_deref(), &row.source, &row.name, false)
        {
            log::warn!(
                "Failed to unmount {}: {err}",
                row.dest.as_deref().unwrap_or(&row.source).display()
            );
        }
    }
}

/// Canonical key for a mount identity: the resolved source path when it can be
/// resolved, the given path otherwise.
fn source_key(source: &Path) -> PathBuf {
    source
        .canonicalize_()
        .unwrap_or_else(|_| source.simplify().into_owned())
}

/// A registry lock, tolerating poisoning: the payloads are plain data, so a
/// panic elsewhere must not make mounting (or the exit hook) panic in turn.
fn lock<T>(mutex: &'static Mutex<T>) -> MutexGuard<'static, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Arms the best-effort exit hook once, on first registration: mounts are
/// detached even on exit paths that skip the shutdown sequence.
#[cfg(target_os = "macos")]
fn arm_exit_hook() {
    use std::sync::OnceLock;

    static ARMED: OnceLock<()> = OnceLock::new();
    ARMED.get_or_init(|| unsafe {
        libc::atexit(detach_on_exit);
    });
}

#[cfg(target_os = "macos")]
extern "C" fn detach_on_exit() {
    shutdown();
}

#[cfg(not(target_os = "macos"))]
fn arm_exit_hook() {}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, atomic::AtomicBool};

    use super::*;

    /// A path no other test (and no real mount) uses; `source_key` leaves it
    /// alone because it cannot be canonicalized.
    fn source(name: &str) -> PathBuf {
        PathBuf::from(format!("/__fist_mount_test__/{name}"))
    }

    fn table_with(
        mount_point: &Path,
        is_local: bool,
    ) -> MountTable {
        MountTable::from_entries(vec![SystemMount {
            mount_point: mount_point.to_path_buf(),
            source: PathBuf::from("srv:/export"),
            fstype: if is_local { "ext4" } else { "nfs4" }.to_string(),
            is_local,
        }])
    }

    #[test]
    fn begin_is_idempotent_per_source() {
        let src = source("flight/disk.img");
        assert!(flight::begin_dmg(&src).is_some());
        assert!(flight::begin_dmg(&src).is_none());

        let rows = MountRegistry::rows_for(&src);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0.status, MountStatus::Pending);
        assert_eq!(rows[0].1, MountState::Pending);
    }

    #[test]
    fn dmg_completion_replaces_the_source_rows() {
        let src = source("complete/disk.img");
        let other = source("complete/other.img");
        let new_dest = source("complete/new");
        MountRegistry::register(MountRow::attached(src.clone(), source("complete/old")));
        MountRegistry::register(MountRow::attached(other.clone(), source("complete/other")));

        assert!(flight::begin_dmg(&src).is_some());
        flight::complete_dmg_ok(&src, std::slice::from_ref(&new_dest), true);

        // the dead attempt and the pending placeholder are both superseded
        let rows = MountRegistry::rows_for(&src);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0.dest.as_deref(), Some(new_dest.as_path()));
        assert_eq!(rows[0].0.status, MountStatus::Success);
        assert!(rows[0].0.ours && rows[0].0.cleanup);
        // another image's row is untouched
        assert_eq!(MountRegistry::rows_for(&other).len(), 1);
    }

    #[test]
    fn complete_err_stamps_the_pending_row_failed() {
        let src = source("err/disk.img");
        assert!(flight::begin_dmg(&src).is_some());
        flight::complete_dmg_err(&src, MountError::new("udisksctl: no such file", Some(1)));

        let rows = MountRegistry::rows_for(&src);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0.status, MountStatus::Failed);
        assert_eq!(rows[0].0.dest, None);
        assert_eq!(
            rows[0].0.last_error,
            Some(MountError::new("udisksctl: no such file", Some(1)))
        );
    }

    #[test]
    fn extract_completion_replaces_the_reserved_workdir() {
        let src = source("extract/archive.zip");
        let workdir = source("extract/archive");
        assert!(flight::begin_extract(&src, &workdir).is_some());
        assert_eq!(
            MountRegistry::rows_for(&src)[0].0.status,
            MountStatus::Pending
        );

        flight::complete_extract(&src, workdir.clone(), MountStatus::Success, None);

        let rows = MountRegistry::rows_for(&src);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0.dest, Some(workdir));
        assert_eq!(rows[0].0.status, MountStatus::Success);
    }

    #[test]
    fn health_drives_the_unresponsive_state() {
        let dest = source("unresponsive/mnt");
        let table = table_with(&dest, false);
        let row = MountRow::remote(PathBuf::from("srv:/export"), dest.clone());
        assert_eq!(row.state_with(&table), MountState::Mounted);

        health::mark_timed_out(&dest, Arc::new(AtomicBool::new(true)));
        assert_eq!(row.state_with(&table), MountState::Unresponsive);
        assert!(row.is_live_with(&table));

        health::clear(&dest);
        assert_eq!(row.state_with(&table), MountState::Mounted);
    }

    #[test]
    fn extract_process_error_prefers_stderr_and_keeps_exit_code() {
        let status = std::process::Command::new("sh")
            .args([
                "-c",
                "echo stdout_msg; echo 'macOS: Error: disk /dev/disk4s1 not found.' >&2; exit 1",
            ])
            .status()
            .unwrap();
        let err = extract_process_error(
            "macOS: Error: disk /dev/disk4s1 not found.\n",
            "stdout_msg\n",
            status,
        );
        assert_eq!(err.message, "macOS: Error: disk /dev/disk4s1 not found.");
        assert_eq!(err.code, Some(1));

        let fallback = extract_process_error("", "line one\nprogress\rline two\n", status);
        assert_eq!(fallback.message, "line one\nline two");
        assert_eq!(fallback.code, Some(1));
    }
}
