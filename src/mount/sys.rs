//! The kernel mount table, and what is mounted outside the registry.
//!
//! Two jobs share one snapshot:
//!
//! - [`MountTable`] is the kernel's own answer to "what is mounted where",
//!   read from `/proc/self/mountinfo` on Linux and from `getfsstat` with
//!   `MNT_NOWAIT` on macOS. Both are served from memory by the kernel, so the
//!   read neither blocks on a dead network mount nor waits for a process to
//!   exit; nothing here ever stats a remote path.
//! - [`discover_all`] pairs that table with the block devices the kernel lists
//!   (loop images, removable disks) so a mount someone else made — the desktop
//!   mounting a USB stick, an image attached in an earlier session — can be
//!   adopted into the mount registry.
//!
//! [`cached_mount_table`] keeps a one-second snapshot for callers on the input
//! path, who ask about the same handful of paths many times per frame.

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// How long a [`cached_mount_table`] snapshot is served before it is rebuilt.
const CACHE_TTL: Duration = Duration::from_secs(1);

/// One mounted filesystem as the kernel reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemMount {
    /// Where the filesystem is mounted.
    pub mount_point: PathBuf,
    /// The device or remote share it was mounted from.
    pub source: PathBuf,
    /// The filesystem type, e.g. `ext4`, `nfs4`, `autofs`.
    pub fstype: String,
    /// Whether the filesystem is on this machine, as opposed to a network
    /// filesystem that a `stat` may hang on.
    pub is_local: bool,
}

/// A snapshot of the kernel mount table.
#[derive(Debug, Clone, Default)]
pub struct MountTable {
    /// Longest mount point first, so a prefix search finds the deepest mount.
    mounts: Vec<SystemMount>,
}

impl MountTable {
    /// Read the current mount table.
    pub fn load() -> Self {
        Self::from_entries(load_mounts())
    }

    /// Build a table from `mounts`, ordering them deepest first.
    pub(crate) fn from_entries(mut mounts: Vec<SystemMount>) -> Self {
        mounts.sort_by(|a, b| {
            b.mount_point
                .as_os_str()
                .len()
                .cmp(&a.mount_point.as_os_str().len())
        });
        Self { mounts }
    }

    /// Every mount, deepest first.
    pub fn entries(&self) -> &[SystemMount] {
        &self.mounts
    }

    /// The non-local mount containing `path`, if any: finds the deepest mount
    /// point that `path` lies under and returns it iff that mount is non-local.
    pub fn non_local_mount(
        &self,
        path: &Path,
    ) -> Option<&Path> {
        let entry = self
            .mounts
            .iter()
            .find(|mount| path.starts_with(&mount.mount_point))?;
        (!entry.is_local).then_some(entry.mount_point.as_path())
    }

    /// Whether a filesystem is mounted at `dest`. Answered from the snapshot
    /// alone: `dest` is never stat'ed, so a dead remote mount cannot hang the
    /// caller.
    pub fn contains_mount_point(
        &self,
        dest: &Path,
    ) -> bool {
        self.mounts.iter().any(|mount| mount.mount_point == dest)
    }

    /// The filesystem type mounted at (or deepest enclosing) `path`, if any.
    pub fn fstype_of(
        &self,
        path: &Path,
    ) -> Option<&str> {
        self.mounts
            .iter()
            .find(|mount| path.starts_with(&mount.mount_point))
            .map(|mount| mount.fstype.as_str())
    }

    /// The mounted network filesystems, excluding the pseudo filesystems that
    /// stand in for a mount appearing on access (automounters) and for kernel
    /// state (devfs).
    pub fn remote_mounts(&self) -> impl Iterator<Item = &SystemMount> {
        self.mounts
            .iter()
            .filter(|mount| !mount.is_local && !is_pseudo_mount(mount))
    }
}

/// Filesystem types that are entries in the kernel table but never a volume a
/// user keeps files on.
const PSEUDO_FSTYPES: [&str; 6] = [
    "autofs",
    "devfs",
    "devfsmount",
    "fuse.gvfsd-fuse",
    "fdesc",
    "synthfs",
];

/// Whether `mount` is an automounter or kernel pseudo filesystem.
fn is_pseudo_mount(mount: &SystemMount) -> bool {
    if PSEUDO_FSTYPES
        .iter()
        .any(|known| mount.fstype.eq_ignore_ascii_case(known))
    {
        return true;
    }
    // macOS automounters are named for the map that resolves them.
    let source = mount.source.to_string_lossy();
    source.starts_with("map ") || source.starts_with("map-")
}

/// One-second snapshot of [`MountTable::load`].
static CACHE: Mutex<Option<(Instant, MountTable)>> = Mutex::new(None);

/// The mount table, at most [`CACHE_TTL`] old.
pub fn cached_mount_table() -> MountTable {
    {
        let cache = cache_lock();
        if let Some((loaded, table)) = cache.as_ref()
            && loaded.elapsed() < CACHE_TTL
        {
            return table.clone();
        }
    }
    let table = MountTable::load();
    update_cached_mount_table(table.clone());
    table
}

/// Run `f` against the mount table, at most [`CACHE_TTL`] old.
///
/// Hands out a reference rather than the clone [`cached_mount_table`]
/// returns, for per-path lookups that would otherwise copy the table once per
/// path. `f` runs while the cache lock is held, so keep it short and free of
/// I/O.
pub fn with_cached_mount_table<R>(f: impl FnOnce(&MountTable) -> R) -> R {
    {
        let cache = cache_lock();
        if let Some((loaded, table)) = cache.as_ref()
            && loaded.elapsed() < CACHE_TTL
        {
            return f(table);
        }
    }
    let table = MountTable::load();
    let out = f(&table);
    update_cached_mount_table(table);
    out
}

/// Cache `table` for subsequent reads through [`cached_mount_table`].
pub fn update_cached_mount_table(table: MountTable) {
    *cache_lock() = Some((Instant::now(), table));
}

/// Drop the cached snapshot, so the next [`cached_mount_table`] reads the
/// kernel table again.
pub fn invalidate_mount_table() {
    *cache_lock() = None;
}

fn cache_lock() -> MutexGuard<'static, Option<(Instant, MountTable)>> {
    CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A mount the registry does not know about yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveredMount {
    /// A mounted disk image: the file it was attached from and where its
    /// volumes appeared.
    Dmg { source: PathBuf, dest: PathBuf },
    /// A mounted partition of a removable disk, such as a USB stick.
    External { device: PathBuf, dest: PathBuf },
    /// A mounted network filesystem.
    Remote {
        source: PathBuf,
        dest: PathBuf,
        fstype: String,
    },
}

/// Every mount in `table` that the registry might adopt.
#[cfg(target_os = "linux")]
pub fn discover_all(table: &MountTable) -> Vec<DiscoveredMount> {
    let mut found = discover_loop_images(table);
    found.extend(discover_removable_volumes(table));
    found.extend(discover_remote_mounts(table));
    found
}

/// Every mount in `table` that the registry might adopt.
#[cfg(target_os = "macos")]
pub fn discover_all(table: &MountTable) -> Vec<DiscoveredMount> {
    let mut found = Vec::new();
    let mut image_destinations = Vec::new();

    for (source, mount_points) in super::backend::all_attached_images() {
        if !source.exists() || !super::backend::is_image_extension(&source) {
            continue;
        }
        for dest in mount_points {
            image_destinations.push(dest.clone());
            found.push(DiscoveredMount::Dmg {
                source: source.clone(),
                dest,
            });
        }
    }

    let entries = table.entries();
    for device in super::backend::external_devices() {
        for mount in entries
            .iter()
            .filter(|mount| is_device_or_partition(&mount.source, &device))
        {
            if image_destinations.contains(&mount.mount_point) {
                continue;
            }
            found.push(DiscoveredMount::External {
                device: mount.source.clone(),
                dest: mount.mount_point.clone(),
            });
        }
    }

    found.extend(discover_remote_mounts(table));
    found
}

/// Every mount in `table` that the registry might adopt.
#[cfg(target_os = "windows")]
pub fn discover_all(table: &MountTable) -> Vec<DiscoveredMount> {
    let mut found = discover_windows_removable_drives(table);
    found.extend(discover_remote_mounts(table));
    found
}

/// Every mount in `table` that the registry might adopt.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn discover_all(_table: &MountTable) -> Vec<DiscoveredMount> {
    Vec::new()
}

/// Whether `source` is `device` itself or one of its partitions: `/dev/sdb`
/// with `/dev/sdb1`, `/dev/mmcblk0` with `/dev/mmcblk0p1`, `/dev/loop0` with
/// `/dev/loop0p1`.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn is_device_or_partition(
    source: &Path,
    device: &Path,
) -> bool {
    let (Some(source), Some(device)) = (source.to_str(), device.to_str()) else {
        return false;
    };
    if source == device {
        return true;
    }
    source
        .strip_prefix(device)
        .is_some_and(|rest| partition_suffix(rest, device))
}

/// Whether `rest`, the part of a device name after `device`, names a partition:
/// digits, optionally preceded by the separator a disk name ending in a digit
/// needs (`p` on `mmcblk0`, `s` on macOS `disk4`). Without the separator the
/// digits extend a name that ends in a letter (`sda` -> `sda1`); anything else
/// is another disk (`disk45` is not a slice of `disk4`).
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn partition_suffix(
    rest: &str,
    device: &str,
) -> bool {
    let digits = rest
        .strip_prefix('p')
        .or_else(|| rest.strip_prefix('s'))
        .unwrap_or(rest);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    digits.len() != rest.len() || !device.ends_with(|c: char| c.is_ascii_digit())
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn discover_remote_mounts(table: &MountTable) -> Vec<DiscoveredMount> {
    table
        .remote_mounts()
        .map(|mount| DiscoveredMount::Remote {
            source: mount.source.clone(),
            dest: mount.mount_point.clone(),
            fstype: mount.fstype.clone(),
        })
        .collect()
}

#[cfg(target_os = "linux")]
const SYS_BLOCK: &str = "/sys/block";

/// Every disk the kernel lists, as its name and its `/sys` directory.
#[cfg(target_os = "linux")]
fn block_devices() -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(SYS_BLOCK) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            )
        })
        .collect()
}

/// The image a loop device maps, when it is one the mount path would accept: a
/// backing file that still exists and has a known image extension. Loop
/// devices also map squashfs snapshots and container layers, hence the filter;
/// a backing file recorded as `(deleted)` is skipped because mounting it again
/// would fail.
#[cfg(target_os = "linux")]
fn loop_image(dir: &Path) -> Option<PathBuf> {
    let backing = std::fs::read_to_string(dir.join("loop/backing_file")).ok()?;
    let backing = backing.trim();
    if backing.is_empty() || backing.ends_with(" (deleted)") {
        return None;
    }
    let path = Path::new(backing);
    if !path.exists() || !super::backend::is_image_extension(path) {
        return None;
    }
    Some(path.canonicalize().unwrap_or_else(|_| path.to_path_buf()))
}

/// Sysfs bus names whose attached block devices are external / hotplug storage
/// (matching how `lsblk` classifies `HOTPLUG=1`, so external USB HDDs/SSDs
/// whose SCSI `removable` bit is `0` are still recognized).
#[cfg(any(target_os = "linux", test))]
const EXTERNAL_BUSES: [&str; 3] = ["usb", "thunderbolt", "ieee1394"];

/// Whether any ancestor of a canonical sysfs device path belongs to an
/// external/hotplug bus (its `subsystem` symlink ends with a bus in
/// [`EXTERNAL_BUSES`], or `"mmc"` with device `type == "SD"` so removable SD
/// cards match without misclassifying soldered internal eMMC).
#[cfg(any(target_os = "linux", test))]
fn has_external_bus_in_sysfs(canonical_device: &Path) -> bool {
    for ancestor in canonical_device.ancestors() {
        // Stop at `/sys` or filesystem root.
        if ancestor == Path::new("/sys") || ancestor.parent().is_none() {
            break;
        }
        if let Ok(target) = std::fs::read_link(ancestor.join("subsystem"))
            && let Some(bus) = target.file_name().and_then(|name| name.to_str())
        {
            if EXTERNAL_BUSES.contains(&bus) {
                return true;
            }
            if bus == "mmc"
                && std::fs::read_to_string(ancestor.join("type"))
                    .is_ok_and(|kind| kind.trim().eq_ignore_ascii_case("SD"))
            {
                return true;
            }
        }
    }
    false
}

/// Whether the block device `dir` (a disk or partition under sysfs) is marked
/// removable or sits behind an external/hotplug bus.
#[cfg(any(target_os = "linux", test))]
fn is_removable_or_external_sysfs(dir: &Path) -> bool {
    if std::fs::read_to_string(dir.join("removable")).is_ok_and(|flag| flag.trim() == "1") {
        return true;
    }
    let Ok(canonical) = dir.canonicalize() else {
        return false;
    };
    // A partition slave (e.g. `dm-0/slaves/sda2` -> `.../block/sda/sda2`) does
    // not have its own `removable` file; the flag lives on its parent disk.
    if canonical.parent().is_some_and(|parent| {
        std::fs::read_to_string(parent.join("removable")).is_ok_and(|flag| flag.trim() == "1")
    }) {
        return true;
    }
    has_external_bus_in_sysfs(&canonical)
}

/// Whether the disk `name` under `sys_block` is an external/removable volume:
/// not a loop mapping, RAM disk, or compressed RAM swap device, and either
/// marked `removable=1`, attached over a hotplug bus (`usb`, `thunderbolt`,
/// `ieee1394`, or SD-type `mmc`), or (for `dm-*` / LUKS) backed by such a
/// disk.
#[cfg(any(target_os = "linux", test))]
fn is_external_disk(
    sys_block: &Path,
    name: &str,
) -> bool {
    let mut visited = std::collections::HashSet::new();
    is_external_disk_inner(sys_block, name, &mut visited)
}

#[cfg(any(target_os = "linux", test))]
fn is_external_disk_inner(
    sys_block: &Path,
    name: &str,
    visited: &mut std::collections::HashSet<String>,
) -> bool {
    if !visited.insert(name.to_string()) {
        return false;
    }
    if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") {
        return false;
    }

    let dir = sys_block.join(name);
    if name.starts_with("dm-") {
        let Ok(slaves) = std::fs::read_dir(dir.join("slaves")) else {
            return false;
        };
        for entry in slaves.flatten() {
            let slave_name = entry.file_name().to_string_lossy().into_owned();
            if slave_name.starts_with("dm-") {
                if is_external_disk_inner(sys_block, &slave_name, visited) {
                    return true;
                }
            } else if !(slave_name.starts_with("loop")
                || slave_name.starts_with("ram")
                || slave_name.starts_with("zram"))
                // loop devices report removable=1 in sysfs; a mapping backed
                // only by them (LUKS in an image) is not an external volume
                && is_removable_or_external_sysfs(&entry.path())
            {
                return true;
            }
        }
        return false;
    }

    is_removable_or_external_sysfs(&dir)
}

/// Whether a mount source corresponds to the block device `device` (or one of
/// its partitions, or a `/dev/mapper/*` symlink resolving to `dm-*`).
#[cfg(target_os = "linux")]
fn mount_matches_device(
    source: &Path,
    device: &Path,
    is_dm: bool,
) -> bool {
    if is_device_or_partition(source, device) {
        return true;
    }
    if is_dm && source.starts_with("/dev/") {
        return std::fs::canonicalize(source).is_ok_and(|resolved| resolved == device);
    }
    false
}

#[cfg(target_os = "linux")]
fn discover_loop_images(table: &MountTable) -> Vec<DiscoveredMount> {
    let mut found = Vec::new();
    for (name, dir) in block_devices() {
        if !name.starts_with("loop") {
            continue;
        }
        let Some(image) = loop_image(&dir) else {
            continue;
        };
        let device = PathBuf::from(format!("/dev/{name}"));
        found.extend(
            table
                .entries()
                .iter()
                .filter(|mount| is_device_or_partition(&mount.source, &device))
                .map(|mount| DiscoveredMount::Dmg {
                    source: image.clone(),
                    dest: mount.mount_point.clone(),
                }),
        );
    }
    found
}

/// Mount points backed by loop devices mapped to `source`, in device name
/// order.
#[cfg(target_os = "linux")]
pub(super) fn loop_mount_points(source: &Path) -> Vec<PathBuf> {
    let canonical_source = source
        .canonicalize()
        .unwrap_or_else(|_| source.to_path_buf());
    let table = MountTable::load();
    let mut devices = block_devices();
    devices.sort_by(|(a, _), (b, _)| a.cmp(b));

    let mut points = Vec::new();
    for (name, dir) in devices {
        if !name.starts_with("loop") {
            continue;
        }
        let Some(image) = loop_image(&dir) else {
            continue;
        };
        if image != canonical_source {
            continue;
        }
        let device = PathBuf::from(format!("/dev/{name}"));
        points.extend(
            table
                .entries()
                .iter()
                .filter(|mount| is_device_or_partition(&mount.source, &device))
                .map(|mount| mount.mount_point.clone()),
        );
    }
    points
}

#[cfg(target_os = "linux")]
fn discover_removable_volumes(table: &MountTable) -> Vec<DiscoveredMount> {
    let sys_block = Path::new(SYS_BLOCK);
    let mut found = Vec::new();
    for (name, _dir) in block_devices() {
        if !is_external_disk(sys_block, &name) {
            continue;
        }
        let is_dm = name.starts_with("dm-");
        let device = PathBuf::from(format!("/dev/{name}"));
        found.extend(
            table
                .entries()
                .iter()
                .filter(|mount| {
                    mount.mount_point != Path::new("/")
                        && mount_matches_device(&mount.source, &device, is_dm)
                })
                .map(|mount| DiscoveredMount::External {
                    device: mount.source.clone(),
                    dest: mount.mount_point.clone(),
                }),
        );
    }
    found
}

/// Read the kernel mount table.
#[cfg(target_os = "linux")]
fn load_mounts() -> Vec<SystemMount> {
    match std::fs::read_to_string("/proc/self/mountinfo") {
        Ok(contents) => parse_mountinfo(&contents),
        Err(_) => Vec::new(),
    }
}

/// Parse `/proc/self/mountinfo`: `pre - post`, where `pre` starts with
/// `mount_id parent_id major:minor root mount_point [mount_opts]`, followed by
/// optional per-mount fields, and `post` starts with
/// `fstype mount_source super_opts`.
#[cfg(any(target_os = "linux", test))]
fn parse_mountinfo(content: &str) -> Vec<SystemMount> {
    content.lines().filter_map(parse_mountinfo_line).collect()
}

#[cfg(any(target_os = "linux", test))]
fn parse_mountinfo_line(line: &str) -> Option<SystemMount> {
    let (pre, post) = line.split_once(" - ")?;
    let mut pre = pre.split_whitespace();
    let _mount_id = pre.next()?;
    let _parent_id = pre.next()?;
    let _major_minor = pre.next()?;
    let _root = pre.next()?;
    let raw_mount_point = pre.next()?;

    let mut post = post.split_whitespace();
    let fstype = post.next()?;
    let raw_source = post.next()?;

    Some(SystemMount {
        mount_point: PathBuf::from(unescape_mountinfo_field(raw_mount_point)),
        source: PathBuf::from(unescape_mountinfo_field(raw_source)),
        fstype: fstype.to_string(),
        is_local: !is_remote_fstype(fstype),
    })
}

/// Undo the octal escaping mountinfo applies to spaces, tabs, newlines, and
/// backslashes in a path field.
#[cfg(any(target_os = "linux", test))]
fn unescape_mountinfo_field(s: &str) -> String {
    s.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// Filesystem types whose reads cross the network, so a `stat` on them can
/// block for as long as the server holds the request.
#[cfg(any(target_os = "linux", test))]
fn is_remote_fstype(fstype: &str) -> bool {
    // a `fuse.` prefix is deliberately not a rule: every non-local filesystem
    // becomes a row in the mounts view ([`discover_remote_mounts`]), so a
    // blanket rule would list local FUSE filesystems (ntfs-3g, mergerfs,
    // encfs) as network volumes and push them into the guarded probe path
    matches!(
        fstype,
        "nfs"
            | "nfs4"
            | "cifs"
            | "smbfs"
            | "smb3"
            | "sshfs"
            | "fuse.sshfs"
            | "fuse.rclone"
            | "fuse.s3fs"
            | "fuse.gcsfuse"
            | "fuse.juicefs"
            | "fuse.gvfsd-fuse"
            | "fuse.glusterfs"
            | "fuse.cephfs"
            | "fuse.davfs2"
            | "fuse.smbnetfs"
            | "fuse.mfs"
            | "vboxsf"
            | "virtiofs"
            | "prl_fs"
            | "vmhgfs"
            | "davfs"
            | "9p"
            | "afs"
            | "ceph"
            | "glusterfs"
            | "lustre"
            | "ncpfs"
            | "autofs"
    )
}

/// Read the kernel mount table.
#[cfg(target_os = "macos")]
fn load_mounts() -> Vec<SystemMount> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;

    // MNT_NOWAIT returns the kernel's cached statfs entries without touching a
    // remote server.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count <= 0 {
        return Vec::new();
    }
    let cap = (count as usize).saturating_add(4);
    let mut buf: Vec<libc::statfs> = vec![unsafe { std::mem::zeroed() }; cap];
    let buf_bytes = (buf.len() * std::mem::size_of::<libc::statfs>()) as libc::c_int;
    let n = unsafe { libc::getfsstat(buf.as_mut_ptr(), buf_bytes, libc::MNT_NOWAIT) };
    if n <= 0 {
        return Vec::new();
    }
    buf.truncate(n as usize);

    buf.into_iter()
        .map(|st| {
            let mount_point = unsafe { CStr::from_ptr(st.f_mntonname.as_ptr()) };
            let source = unsafe { CStr::from_ptr(st.f_mntfromname.as_ptr()) };
            let fstype = unsafe { CStr::from_ptr(st.f_fstypename.as_ptr()) };
            SystemMount {
                mount_point: PathBuf::from(OsStr::from_bytes(mount_point.to_bytes())),
                source: PathBuf::from(OsStr::from_bytes(source.to_bytes())),
                fstype: fstype.to_string_lossy().into_owned(),
                is_local: (st.f_flags & libc::MNT_LOCAL as u32) != 0,
            }
        })
        .collect()
}

/// Split a Windows double-NUL-terminated UTF-16 string list into strings.
#[cfg(any(target_os = "windows", test))]
fn parse_wide_multi_sz(buf: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    for (idx, &ch) in buf.iter().enumerate() {
        if ch == 0 {
            if idx == start {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[start..idx]));
            start = idx + 1;
        }
    }
    out
}

/// Read the mounted volumes and mapped network drives on Windows.
///
/// Local drives and NTFS folder mount points are read from `FindFirstVolumeW` +
/// `GetVolumePathNamesForVolumeNameW` and `GetLogicalDriveStringsW`; mapped
/// network drives (`DRIVE_REMOTE`) are read through `WNetGetConnectionW` from
/// the local redirector table without touching the remote server or blocking on
/// dead shares.
#[cfg(target_os = "windows")]
fn load_mounts() -> Vec<SystemMount> {
    use windows_sys::Win32::{
        Foundation::{ERROR_MORE_DATA, GetLastError, INVALID_HANDLE_VALUE, MAX_PATH, NO_ERROR},
        NetworkManagement::WNet::WNetGetConnectionW,
        Storage::FileSystem::{
            FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDriveTypeW,
            GetLogicalDriveStringsW, GetVolumeInformationW, GetVolumePathNamesForVolumeNameW,
        },
        System::WindowsProgramming::DRIVE_REMOTE,
    };

    fn to_wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn from_wide_z(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    fn query_local_fstype(root_z: &[u16]) -> String {
        let mut fs_buf = [0u16; MAX_PATH as usize + 1];
        let ok = unsafe {
            GetVolumeInformationW(
                root_z.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_buf.as_mut_ptr(),
                fs_buf.len() as u32,
            )
        };
        if ok != 0 {
            from_wide_z(&fs_buf)
        } else {
            String::new()
        }
    }

    fn query_remote_connection(drive_root: &str) -> Option<String> {
        let local_name = drive_root.trim_end_matches(['\\', '/']);
        let local_z = to_wide_z(local_name);
        let mut len = MAX_PATH + 1;
        let mut buf = vec![0u16; len as usize];
        let mut rc = unsafe { WNetGetConnectionW(local_z.as_ptr(), buf.as_mut_ptr(), &mut len) };
        if rc == ERROR_MORE_DATA && len > 0 {
            buf.resize(len as usize, 0);
            rc = unsafe { WNetGetConnectionW(local_z.as_ptr(), buf.as_mut_ptr(), &mut len) };
        }
        if rc == NO_ERROR {
            let conn = from_wide_z(&buf);
            if !conn.is_empty() {
                return Some(conn);
            }
        }
        None
    }

    let mut mounts: Vec<SystemMount> = Vec::new();

    // 1. Mounted local volumes and NTFS directory mount points (`C:\`, `C:\mnt\vol\`).
    let mut vol_buf = vec![0u16; 1024];
    let handle = unsafe { FindFirstVolumeW(vol_buf.as_mut_ptr(), vol_buf.len() as u32) };
    if handle != INVALID_HANDLE_VALUE {
        loop {
            let volume_guid = from_wide_z(&vol_buf);
            let vol_z = to_wide_z(&volume_guid);

            let mut path_buf = vec![0u16; 1024];
            let mut needed = 0u32;
            let mut ok = unsafe {
                GetVolumePathNamesForVolumeNameW(
                    vol_z.as_ptr(),
                    path_buf.as_mut_ptr(),
                    path_buf.len() as u32,
                    &mut needed,
                )
            };
            if ok == 0 && unsafe { GetLastError() } == ERROR_MORE_DATA && needed > 0 {
                path_buf.resize(needed as usize, 0);
                ok = unsafe {
                    GetVolumePathNamesForVolumeNameW(
                        vol_z.as_ptr(),
                        path_buf.as_mut_ptr(),
                        path_buf.len() as u32,
                        &mut needed,
                    )
                };
            }
            if ok != 0 {
                let source = PathBuf::from(volume_guid.trim_end_matches('\\'));
                for mount_str in parse_wide_multi_sz(&path_buf) {
                    let mount_z = to_wide_z(&mount_str);
                    if unsafe { GetDriveTypeW(mount_z.as_ptr()) } == DRIVE_REMOTE {
                        continue;
                    }
                    let fstype = query_local_fstype(&mount_z);
                    let mount_point = PathBuf::from(mount_str);
                    if !mounts.iter().any(|m| m.mount_point == mount_point) {
                        mounts.push(SystemMount {
                            mount_point,
                            source: source.clone(),
                            fstype,
                            is_local: true,
                        });
                    }
                }
            }

            vol_buf.fill(0);
            if unsafe { FindNextVolumeW(handle, vol_buf.as_mut_ptr(), vol_buf.len() as u32) } == 0 {
                break;
            }
        }
        unsafe {
            FindVolumeClose(handle);
        }
    }

    // 2. Drive letters (`C:\`, `Z:\`, etc.) — covers mapped network drives and
    //    virtual/subst drives not surfaced by FindFirstVolumeW.
    let mut len = unsafe { GetLogicalDriveStringsW(0, std::ptr::null_mut()) };
    if len > 0 {
        let mut drives_buf = vec![0u16; len as usize + 1];
        len = unsafe { GetLogicalDriveStringsW(drives_buf.len() as u32, drives_buf.as_mut_ptr()) };
        if len > 0 {
            for drive in parse_wide_multi_sz(&drives_buf) {
                let mount_point = PathBuf::from(&drive);
                if mounts.iter().any(|m| m.mount_point == mount_point) {
                    continue;
                }
                let drive_z = to_wide_z(&drive);
                let drive_type = unsafe { GetDriveTypeW(drive_z.as_ptr()) };
                if drive_type == DRIVE_REMOTE {
                    let source = PathBuf::from(
                        query_remote_connection(&drive).unwrap_or_else(|| drive.clone()),
                    );
                    mounts.push(SystemMount {
                        mount_point,
                        source,
                        fstype: "remote".to_string(),
                        is_local: false,
                    });
                } else {
                    let fstype = query_local_fstype(&drive_z);
                    if !fstype.is_empty() {
                        mounts.push(SystemMount {
                            mount_point,
                            source: PathBuf::from(drive.trim_end_matches('\\')),
                            fstype,
                            is_local: true,
                        });
                    }
                }
            }
        }
    }

    mounts
}

#[cfg(target_os = "windows")]
fn windows_volume_device_path(mount: &SystemMount) -> Option<String> {
    let src = mount.source.to_string_lossy();
    let trimmed = src.trim_end_matches('\\');
    // A volume GUID path must omit the trailing backslash to open the volume
    // device stack for DeviceIoControl (a trailing backslash opens the root
    // directory instead).
    if trimmed.starts_with(r"\\?\") || trimmed.starts_with(r"\\.\") {
        return Some(trimmed.to_string());
    }
    let mp = mount.mount_point.to_string_lossy();
    let bytes = mp.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Some(format!(r"\\.\{}:", bytes[0] as char));
    }
    None
}

/// Whether the Windows volume sits on an external bus (USB, FireWire, SD, MMC)
/// or reports `RemovableMedia` — covers external USB HDDs/SSDs that Windows
/// reports as `DRIVE_FIXED` rather than `DRIVE_REMOVABLE`.
#[cfg(target_os = "windows")]
fn is_windows_external_bus(mount: &SystemMount) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            BusType1394, BusTypeMmc, BusTypeSd, BusTypeUsb, CreateFileW, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
                STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
            },
        },
    };

    let Some(dev_path) = windows_volume_device_path(mount) else {
        return false;
    };
    let wide: Vec<u16> = dev_path.encode_utf16().chain(std::iter::once(0)).collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0, // metadata-only query: no admin rights required
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return false;
    }

    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    // The descriptor is a header followed by the vendor/product/serial strings
    // its offsets point into, so the query needs room past the header: a buffer
    // sized for the header alone is refused with ERROR_INSUFFICIENT_BUFFER.
    #[repr(C)]
    struct DescriptorBuf {
        desc: STORAGE_DEVICE_DESCRIPTOR,
        tail: [u8; 1024],
    }

    let mut buf = DescriptorBuf {
        desc: STORAGE_DEVICE_DESCRIPTOR::default(),
        tail: [0; 1024],
    };
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&query as *const STORAGE_PROPERTY_QUERY).cast(),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            (&mut buf as *mut DescriptorBuf).cast(),
            std::mem::size_of::<DescriptorBuf>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        return false;
    }
    buf.desc.RemovableMedia
        || [BusTypeUsb, BusType1394, BusTypeSd, BusTypeMmc].contains(&buf.desc.BusType)
}

#[cfg(target_os = "windows")]
fn discover_windows_removable_drives(table: &MountTable) -> Vec<DiscoveredMount> {
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_REMOVABLE,
    };

    let system_drive = std::env::var("SystemDrive")
        .ok()
        .map(|d| d.trim_end_matches(['\\', '/']).to_string());

    table
        .entries()
        .iter()
        .filter(|mount| {
            if !mount.is_local {
                return false;
            }
            let wide: Vec<u16> = mount
                .mount_point
                .as_os_str()
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            if unsafe { GetDriveTypeW(wide.as_ptr()) } == DRIVE_REMOVABLE {
                return true;
            }
            if let Some(sys) = system_drive.as_deref() {
                let mp = mount.mount_point.to_string_lossy();
                let root = mp.trim_end_matches(['\\', '/']);
                if root.eq_ignore_ascii_case(sys) {
                    return false;
                }
            }
            is_windows_external_bus(mount)
        })
        .map(|mount| DiscoveredMount::External {
            device: mount.source.clone(),
            dest: mount.mount_point.clone(),
        })
        .collect()
}

/// Read the kernel mount table.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn load_mounts() -> Vec<SystemMount> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount(
        mount_point: &str,
        fstype: &str,
        is_local: bool,
    ) -> SystemMount {
        SystemMount {
            mount_point: PathBuf::from(mount_point),
            source: PathBuf::from("/dev/test"),
            fstype: fstype.to_string(),
            is_local,
        }
    }

    #[test]
    fn mountinfo_fields_are_unescaped() {
        let content = "\
36 35 98:0 / / rw,relatime shared:1 - ext4 /dev/sda2 rw
37 36 0:22 / /mnt/My\\040Disk rw shared:5 - nfs4 server:/export rw,vers=4.2
38 37 0:23 / /mnt/tab rw - ext4 /dev/loop0\\011image rw
";
        let mounts = parse_mountinfo(content);
        assert_eq!(mounts.len(), 3);
        assert_eq!(mounts[1].mount_point, PathBuf::from("/mnt/My Disk"));
        assert_eq!(mounts[1].source, PathBuf::from("server:/export"));
        assert_eq!(mounts[2].mount_point, PathBuf::from("/mnt/tab"));
        assert_eq!(mounts[2].source, PathBuf::from("/dev/loop0\timage"));
    }

    #[test]
    fn mountinfo_optional_fields_are_tolerated() {
        let content = "\
40 1 8:1 / /media rw - vfat /dev/sdb1 rw
41 1 8:2 / /data rw shared:2 master:2 propagate_from:3 - ext4 /dev/sdb2 rw
not a mount line
42 1 8:3 / /broken
";
        let mounts = parse_mountinfo(content);
        assert_eq!(mounts.len(), 2);
        assert_eq!(mounts[1].mount_point, PathBuf::from("/data"));
    }

    #[test]
    fn network_filesystems_are_not_local() {
        let content = "1 0 0:1 / /mnt/nfs rw - nfs4 srv:/x rw\n\
2 0 0:2 / /mnt/disk rw - ext4 /dev/sda1 rw\n";
        let mounts = parse_mountinfo(content);
        assert!(!mounts[0].is_local);
        assert!(mounts[1].is_local);
    }

    #[test]
    fn non_local_mount_picks_the_deepest_prefix() {
        let table = MountTable::from_entries(vec![
            mount("/", "sysfs", true),
            mount("/mnt/net", "nfs4", false),
            mount("/mnt/net/deep", "cifs", false),
            mount("/mnt/local", "ext4", true),
        ]);
        assert_eq!(
            table.non_local_mount(Path::new("/mnt/net/deep/file")),
            Some(Path::new("/mnt/net/deep"))
        );
        assert_eq!(
            table.non_local_mount(Path::new("/mnt/net/file")),
            Some(Path::new("/mnt/net"))
        );
        assert_eq!(table.non_local_mount(Path::new("/mnt/local/file")), None);
        assert_eq!(table.non_local_mount(Path::new("/elsewhere")), None);
    }

    #[test]
    fn mount_points_are_matched_from_the_table_alone() {
        let table = MountTable::from_entries(vec![
            mount("/", "ext4", true),
            mount("/run/media/me/STICK", "vfat", true),
        ]);
        assert!(table.contains_mount_point(Path::new("/run/media/me/STICK")));
        assert!(!table.contains_mount_point(Path::new("/run/media/me/STICK/inner")));
        assert!(!table.contains_mount_point(Path::new("/run/media/me")));
    }

    #[test]
    fn remote_mounts_skip_automounters_and_local_filesystems() {
        let mut automount = mount("/net", "autofs", false);
        automount.source = PathBuf::from("/etc/auto_master");
        let mut map = mount("/home", "nfs", false);
        map.source = PathBuf::from("map auto_home");
        let table = MountTable::from_entries(vec![
            mount("/", "ext4", true),
            automount,
            map,
            mount("/Volumes/dev", "devfs", false),
            mount("/run/user/1000/gvfs", "fuse.gvfsd-fuse", false),
            mount("/mnt/net", "nfs4", false),
        ]);
        let remote: Vec<_> = table
            .remote_mounts()
            .map(|mount| mount.mount_point.as_path())
            .collect();
        assert_eq!(remote, vec![Path::new("/mnt/net")]);
        assert_eq!(
            table.non_local_mount(Path::new("/run/user/1000/gvfs/sftp:host=box")),
            Some(Path::new("/run/user/1000/gvfs"))
        );
    }

    #[test]
    fn partitions_are_matched_to_their_disk() {
        let disk = Path::new("/dev/sdb");
        assert!(is_device_or_partition(Path::new("/dev/sdb"), disk));
        assert!(is_device_or_partition(Path::new("/dev/sdb1"), disk));
        assert!(is_device_or_partition(Path::new("/dev/sdb12"), disk));
        assert!(!is_device_or_partition(Path::new("/dev/sdbb"), disk));
        assert!(!is_device_or_partition(Path::new("/dev/sda1"), disk));
        assert!(!is_device_or_partition(Path::new("/dev/sdb-ext"), disk));

        let card = Path::new("/dev/mmcblk0");
        assert!(is_device_or_partition(Path::new("/dev/mmcblk0p1"), card));
        assert!(!is_device_or_partition(Path::new("/dev/mmcblk0p"), card));
        assert!(!is_device_or_partition(Path::new("/dev/mmcblk01"), card));

        let loop_device = Path::new("/dev/loop0");
        assert!(is_device_or_partition(Path::new("/dev/loop0"), loop_device));
        assert!(is_device_or_partition(
            Path::new("/dev/loop0p1"),
            loop_device
        ));
        assert!(!is_device_or_partition(
            Path::new("/dev/loop0x"),
            loop_device
        ));

        // macOS names partitions `disk4s2`, on whole disk `disk4`
        let slice = Path::new("/dev/disk4");
        assert!(is_device_or_partition(Path::new("/dev/disk4s2"), slice));
        assert!(!is_device_or_partition(Path::new("/dev/disk4s"), slice));
        assert!(!is_device_or_partition(Path::new("/dev/disk45"), slice));
    }

    #[test]
    fn windows_multi_sz_parses_double_nul_lists() {
        let wide: Vec<u16> = "C:\\\0D:\\\0Z:\\\0\0".encode_utf16().collect();
        assert_eq!(parse_wide_multi_sz(&wide), vec!["C:\\", "D:\\", "Z:\\"]);
        assert!(parse_wide_multi_sz(&[0, 0]).is_empty());
        assert!(parse_wide_multi_sz(&[]).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn external_disk_detects_usb_bus_removable_and_dm_slaves() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let sys_block = root.path().join("block");
        let bus = root.path().join("bus");
        std::fs::create_dir_all(&sys_block).unwrap();
        std::fs::create_dir_all(bus.join("usb")).unwrap();
        std::fs::create_dir_all(bus.join("pci")).unwrap();
        std::fs::create_dir_all(bus.join("scsi")).unwrap();
        std::fs::create_dir_all(bus.join("mmc")).unwrap();

        // USB HDD: removable=0, ancestor has subsystem -> bus/usb
        let usb_iface = root.path().join("devices/pci0/usb4/4-2/4-2:1.0");
        let usb_disk = usb_iface.join("host6/block/sda");
        let usb_part = usb_disk.join("sda2");
        std::fs::create_dir_all(&usb_part).unwrap();
        std::fs::write(usb_disk.join("removable"), "0\n").unwrap();
        symlink(bus.join("usb"), usb_iface.join("subsystem")).unwrap();
        symlink(bus.join("scsi"), usb_disk.join("subsystem")).unwrap();
        symlink(&usb_disk, sys_block.join("sda")).unwrap();

        // Internal NVMe: removable=0, pci subsystem only
        let nvme_disk = root.path().join("devices/pci0/nvme0/nvme0n1");
        std::fs::create_dir_all(&nvme_disk).unwrap();
        std::fs::write(nvme_disk.join("removable"), "0\n").unwrap();
        symlink(bus.join("pci"), root.path().join("devices/pci0/subsystem")).unwrap();
        symlink(&nvme_disk, sys_block.join("nvme0n1")).unwrap();

        // Removable flash stick on non-usb mock path: removable=1
        let stick = root.path().join("devices/pci0/block/sdb");
        std::fs::create_dir_all(&stick).unwrap();
        std::fs::write(stick.join("removable"), "1\n").unwrap();
        symlink(&stick, sys_block.join("sdb")).unwrap();

        // LUKS dm-0 backed by USB partition sda2
        let dm0 = sys_block.join("dm-0");
        std::fs::create_dir_all(dm0.join("slaves")).unwrap();
        symlink(&usb_part, dm0.join("slaves/sda2")).unwrap();

        // LUKS dm-1 backed by internal nvme0n1
        let dm1 = sys_block.join("dm-1");
        std::fs::create_dir_all(dm1.join("slaves")).unwrap();
        symlink(&nvme_disk, dm1.join("slaves/nvme0n1")).unwrap();

        // LUKS dm-2 backed by a loop device: sysfs reports loop removable=1,
        // but a mapping inside an attached image is not an external volume
        let loop0 = sys_block.join("loop0");
        std::fs::create_dir_all(&loop0).unwrap();
        std::fs::write(loop0.join("removable"), "1\n").unwrap();
        let dm2 = sys_block.join("dm-2");
        std::fs::create_dir_all(dm2.join("slaves")).unwrap();
        symlink(&loop0, dm2.join("slaves/loop0")).unwrap();

        // Soldered eMMC on mmc bus: type=MMC, removable=0 -> internal
        let emmc_dev = root.path().join("devices/mmc0/mmc0:0001");
        let emmc_disk = emmc_dev.join("block/mmcblk0");
        std::fs::create_dir_all(&emmc_disk).unwrap();
        std::fs::write(emmc_dev.join("type"), "MMC\n").unwrap();
        std::fs::write(emmc_disk.join("removable"), "0\n").unwrap();
        symlink(bus.join("mmc"), emmc_dev.join("subsystem")).unwrap();
        symlink(&emmc_disk, sys_block.join("mmcblk0")).unwrap();

        // Removable SD card on mmc bus: type=SD, removable=0 -> external
        let sd_dev = root.path().join("devices/mmc1/mmc1:aaaa");
        let sd_disk = sd_dev.join("block/mmcblk1");
        std::fs::create_dir_all(&sd_disk).unwrap();
        std::fs::write(sd_dev.join("type"), "SD\n").unwrap();
        std::fs::write(sd_disk.join("removable"), "0\n").unwrap();
        symlink(bus.join("mmc"), sd_dev.join("subsystem")).unwrap();
        symlink(&sd_disk, sys_block.join("mmcblk1")).unwrap();

        assert!(is_external_disk(&sys_block, "sda"));
        assert!(is_external_disk(&sys_block, "sdb"));
        assert!(is_external_disk(&sys_block, "dm-0"));
        assert!(is_external_disk(&sys_block, "mmcblk1"));
        assert!(!is_external_disk(&sys_block, "nvme0n1"));
        assert!(!is_external_disk(&sys_block, "dm-1"));
        assert!(!is_external_disk(&sys_block, "loop0"));
        assert!(!is_external_disk(&sys_block, "mmcblk0"));
        assert!(!is_external_disk(&sys_block, "dm-2"));
    }
}
