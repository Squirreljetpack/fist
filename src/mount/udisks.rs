//! Linux backend: disk images (`.iso`, `.img`, `.cdr`, `.toast`) and external
//! volumes via `org.freedesktop.UDisks2` over D-Bus.
//!
//! `Manager.LoopSetup` maps the image through a loop device and scans it for
//! partitions; every filesystem the mapping exposes is then mounted via
//! `Filesystem.Mount` and udisks2 picks the mount point
//! (`/run/media/<user>/<label>`). Existing loop mounts are read via sysfs and
//! the kernel mount table in [`attached_at`], while forced `detach_row` finds
//! remaining loop mappings via `ObjectManager.GetManagedObjects` and
//! `Loop.Delete` frees the device once nothing on it is mounted.
//!
//! Calls use `Connection::call_method` directly (no `Introspect` round trips)
//! with `auth.no_user_interaction = false`, allowing desktop GUI polkit agents
//! to prompt cleanly without `udisksctl` ever spawning `pkttyagent` on `/dev/tty`.
//!
//! Because the kernel mounts whatever filesystem the image holds, `.dmg` is not
//! accepted here: it is Apple's own container format and needs `dmg2img` first.

#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::{
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

#[cfg(target_os = "linux")]
use cba::broc::has;
#[cfg(target_os = "linux")]
use zbus::{OwnedObjectPath, OwnedVariant, Variant};

use super::MountError;
#[cfg(target_os = "linux")]
use super::output_error;
#[cfg(target_os = "linux")]
use super::same_device;

#[cfg(target_os = "linux")]
const UDISKS_DEST: &str = "org.freedesktop.UDisks2";
#[cfg(target_os = "linux")]
const UDISKS_ROOT: &str = "/org/freedesktop/UDisks2";
#[cfg(target_os = "linux")]
const UDISKS_MANAGER: &str = "/org/freedesktop/UDisks2/Manager";
#[cfg(target_os = "linux")]
const IFACE_MANAGER: &str = "org.freedesktop.UDisks2.Manager";
#[cfg(target_os = "linux")]
const IFACE_BLOCK: &str = "org.freedesktop.UDisks2.Block";
#[cfg(target_os = "linux")]
const IFACE_FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
#[cfg(target_os = "linux")]
const IFACE_LOOP: &str = "org.freedesktop.UDisks2.Loop";
#[cfg(target_os = "linux")]
const IFACE_PARTITION: &str = "org.freedesktop.UDisks2.Partition";
#[cfg(target_os = "linux")]
const IFACE_PARTITION_TABLE: &str = "org.freedesktop.UDisks2.PartitionTable";

/// Drive an async D-Bus future on `fist`'s multi-threaded Tokio runtime.
///
/// Callers may be Tokio worker or `spawn_blocking` threads; the calling thread
/// blocks for the whole round trip, so the input path must only reach this with
/// work whose latency the UI can absorb.
#[cfg(target_os = "linux")]
fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

#[cfg(target_os = "linux")]
async fn system_connection() -> Result<zbus::Connection, MountError> {
    static CONNECTION: tokio::sync::OnceCell<zbus::Connection> = tokio::sync::OnceCell::const_new();
    CONNECTION
        .get_or_try_init(zbus::Connection::system)
        .await
        .cloned()
        .map_err(dbus_error)
}

#[cfg(target_os = "linux")]
fn dbus_error(err: zbus::Error) -> MountError {
    match &err {
        zbus::Error::MethodError(name, msg, _) => {
            let text = msg
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| name.as_str());
            MountError::msg(text)
        }
        _ => MountError::msg(err.to_string()),
    }
}

#[cfg(target_os = "linux")]
fn udisks_available() -> bool {
    static UDISKS_AVAILABLE: AtomicBool = AtomicBool::new(false);
    if UDISKS_AVAILABLE.load(Ordering::Relaxed) {
        return true;
    }
    let available = block_on(async {
        let Ok(conn) = system_connection().await else {
            return false;
        };
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else {
            return false;
        };
        let Ok(bus_name) = UDISKS_DEST.try_into() else {
            return false;
        };
        if dbus.name_has_owner(bus_name).await.unwrap_or(false) {
            return true;
        }
        dbus.list_activatable_names()
            .await
            .is_ok_and(|names| names.iter().any(|name| name.as_str() == UDISKS_DEST))
    });
    if available {
        UDISKS_AVAILABLE.store(true, Ordering::Relaxed);
    }
    available
}

/// Whether `path` is a disk image this backend can mount: a known extension and
/// `org.freedesktop.UDisks2` available on the system D-Bus.
#[cfg(target_os = "linux")]
pub fn supported(path: &Path) -> bool {
    super::is_image_extension(path) && udisks_available()
}

#[cfg(not(target_os = "linux"))]
pub fn supported(_path: &Path) -> bool {
    false
}

/// Maps `source` and mounts every filesystem the mapping exposes, returning the
/// mount points udisks2 chose, in device order.
#[cfg(target_os = "linux")]
pub fn mount(source: &Path) -> Result<Vec<PathBuf>, MountError> {
    let file = std::fs::File::open(source)
        .map_err(|err| MountError::msg(format!("{}: {err}", source.display())))?;

    block_on(async move {
        let conn = system_connection().await?;
        let mut options = auth_options();
        options.insert("read-only", Variant::from(true));
        let fd = zbus::Fd::from(&file);
        let loop_path: OwnedObjectPath = call_udisks(
            &conn,
            UDISKS_MANAGER,
            IFACE_MANAGER,
            "LoopSetup",
            &(fd, &options),
        )
        .await?;

        let result: Result<Vec<PathBuf>, MountError> = async {
            // Wait briefly for kernel/udev partition probing to register child filesystems.
            let mut objects = managed_objects(&conn).await?;
            let mut members = fs_members(&objects, &loop_path);
            for _ in 0..5 {
                if !members.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                objects = managed_objects(&conn).await?;
                members = fs_members(&objects, &loop_path);
            }

            let mut failure = None;
            let mut points = Vec::new();
            for member in members {
                let mut member_points = object_mount_points(&objects, &member);
                if member_points.is_empty() {
                    match mount_object(&conn, &member).await {
                        Ok(point) => member_points.push(point),
                        Err(err) => failure = failure.or(Some(err)),
                    }
                }
                points.extend(member_points);
            }

            if points.is_empty() {
                return Err(failure.unwrap_or_else(|| MountError::msg("udisks2 mounted nothing")));
            }
            Ok(points)
        }
        .await;

        if result.is_err() {
            let _ = delete_loop_object(&conn, &loop_path).await;
        }
        result
    })
}

#[cfg(not(target_os = "linux"))]
pub fn mount(_source: &Path) -> Result<Vec<PathBuf>, MountError> {
    Err(MountError::msg(
        "mounting is not supported on this platform",
    ))
}

/// Where `source` is already mounted, if it is: the answer covers mappings this
/// process never set up, which would otherwise be mapped a second time.
#[cfg(target_os = "linux")]
pub fn attached_at(source: &Path) -> Option<Vec<PathBuf>> {
    let points = super::sys::loop_mount_points(source);
    (!points.is_empty()).then_some(points)
}

#[cfg(not(target_os = "linux"))]
pub fn attached_at(_source: &Path) -> Option<Vec<PathBuf>> {
    None
}

/// Every unmounted filesystem UDisks2 knows about, sorted by device node, or
/// `None` when the daemon cannot answer.
///
/// `HintIgnore` (udev `UDISKS_IGNORE`) keeps a device out of the user's view,
/// and loop-backed devices belong to the image mounts rather than to the drive
/// list, so both are skipped. `HintSystem` is deliberately not consulted: the
/// desktop lists internal disks too, which is what keeps a dual-boot machine's
/// data partitions reachable.
#[cfg(target_os = "linux")]
pub fn unmounted_volumes() -> Option<Vec<super::UnmountedVolume>> {
    block_on(async {
        let conn = system_connection().await.ok()?;
        let objects = managed_objects(&conn).await.ok()?;

        let mut volumes = Vec::new();
        for obj_path in objects.keys() {
            let Some(filesystem) = iface_props(&objects, obj_path, IFACE_FILESYSTEM) else {
                continue;
            };
            if !prop_c_paths(filesystem, "MountPoints").is_empty() {
                continue;
            }
            let Some(block) = iface_props(&objects, obj_path, IFACE_BLOCK) else {
                continue;
            };
            if prop_bool(block, "HintIgnore") == Some(true) {
                continue;
            }
            if parent_loop_of(&objects, obj_path).is_some() {
                continue;
            }
            let Some(device) = prop_c_path(block, "Device") else {
                continue;
            };
            volumes.push(super::UnmountedVolume {
                device,
                label: prop_string(block, "IdLabel").unwrap_or_default(),
                fs_type: prop_string(block, "IdType").unwrap_or_default(),
            });
        }
        volumes.sort_by(|a, b| a.device.cmp(&b.device));
        Some(volumes)
    })
}

/// Unmounts whatever `mount_point` maps, or, with `force`, whatever `source`
/// still maps, reporting whether there was anything to unmount.
///
/// A mount point that is still mounted names the loop device to unmount and
/// free. Forcing also covers a row whose mount points are gone: the loop
/// mappings are found back by `source`, so an image whose filesystems were
/// ejected but whose loop device survives is freed too.
#[cfg(target_os = "linux")]
pub fn detach_row(
    mount_point: Option<&Path>,
    source: &Path,
    force: bool,
) -> Result<bool, MountError> {
    block_on(async {
        let conn = system_connection().await?;
        let objects = managed_objects(&conn).await?;

        if let Some(loop_path) = mount_point
            .and_then(|mp| find_block_by_mount_point(&objects, mp))
            .and_then(|obj| parent_loop_of(&objects, &obj))
        {
            detach_loop_object(&conn, &objects, &loop_path, force).await?;
            return Ok(true);
        }

        if !force {
            return Ok(false);
        }

        let loops = find_loops_for_source(&objects, source);
        if loops.is_empty() {
            return Ok(false);
        }

        for loop_path in loops {
            detach_loop_object(&conn, &objects, &loop_path, true).await?;
        }
        Ok(true)
    })
}

#[cfg(not(target_os = "linux"))]
pub fn detach_row(
    _mount_point: Option<&Path>,
    _source: &Path,
    _force: bool,
) -> Result<bool, MountError> {
    Err(MountError::msg(
        "unmounting is not supported on this platform",
    ))
}

/// Mounts the filesystem on the external `device`, or reports the mount points
/// it already has.
#[cfg(target_os = "linux")]
pub fn mount_external(device: &Path) -> Result<Vec<PathBuf>, MountError> {
    block_on(async {
        let conn = system_connection().await?;
        let objects = managed_objects(&conn).await?;
        let obj = find_block_by_device(&objects, device).ok_or_else(|| {
            MountError::msg(format!("udisks2: device {} not found", device.display()))
        })?;

        let existing = object_mount_points(&objects, &obj);
        if !existing.is_empty() {
            return Ok(existing);
        }

        let point = mount_object(&conn, &obj).await?;
        if point.as_os_str().is_empty() {
            return Err(MountError::msg(format!(
                "udisks2 mounted nothing for {}",
                device.display()
            )));
        }
        Ok(vec![point])
    })
}

#[cfg(not(target_os = "linux"))]
pub fn mount_external(_device: &Path) -> Result<Vec<PathBuf>, MountError> {
    Err(MountError::msg(
        "mounting is not supported on this platform",
    ))
}

/// Unmounts the filesystem at `mount_point`, which belongs to an external
/// device rather than to a mapping this backend made.
#[cfg(target_os = "linux")]
pub fn unmount_external(
    mount_point: &Path,
    force: bool,
) -> Result<bool, MountError> {
    block_on(async {
        let conn = system_connection().await?;
        let objects = managed_objects(&conn).await?;
        let Some(obj) = find_block_by_mount_point(&objects, mount_point) else {
            return Ok(false);
        };

        match unmount_object(&conn, &obj, force).await {
            Ok(()) => Ok(true),
            // a busy filesystem refuses the forced unmount too; a lazy unmount
            // detaches it from the namespace all the same
            Err(_) if force => lazy_umount(mount_point).map(|()| true),
            Err(err) => Err(err),
        }
    })
}

#[cfg(not(target_os = "linux"))]
pub fn unmount_external(
    _mount_point: &Path,
    _force: bool,
) -> Result<bool, MountError> {
    Err(MountError::msg(
        "unmounting is not supported on this platform",
    ))
}

/// Unmounts the filesystem at `mount_point`, which belongs to a remote or FUSE
/// mount rather than to a device: `umount` first, then the `fusermount` helper
/// the kernel handed the mount to.
#[cfg(target_os = "linux")]
pub fn unmount_remote(
    mount_point: &Path,
    force: bool,
) -> Result<bool, MountError> {
    let mut umount = command("umount");
    if force {
        umount.arg("-l");
    }
    umount.arg(mount_point);

    let mut attempts = vec![umount];
    attempts.extend(fusermount(mount_point, force));

    let mut failure = None;
    for mut attempt in attempts {
        match run(&mut attempt) {
            Ok(_) => return Ok(true),
            Err(err) => failure = failure.or(Some(err)),
        }
    }

    let failure = failure.unwrap_or_else(|| MountError::msg("unmounting failed"));
    if not_mounted(&failure.message) {
        return Ok(false);
    }
    Err(failure)
}

#[cfg(not(target_os = "linux"))]
pub fn unmount_remote(
    _mount_point: &Path,
    _force: bool,
) -> Result<bool, MountError> {
    Err(MountError::msg(
        "unmounting is not supported on this platform",
    ))
}

#[cfg(target_os = "linux")]
fn auth_options<'a>() -> HashMap<&'a str, Variant<'a>> {
    HashMap::from([("auth.no_user_interaction", Variant::from(false))])
}

#[cfg(target_os = "linux")]
async fn call_udisks<R, B>(
    conn: &zbus::Connection,
    path: &str,
    iface: &str,
    method: &str,
    body: &B,
) -> Result<R, MountError>
where
    R: serde::de::DeserializeOwned + zbus::zvariant::Type,
    B: serde::ser::Serialize + zbus::zvariant::DynamicType,
{
    let reply = conn
        .call_method(Some(UDISKS_DEST), path, Some(iface), method, body)
        .await
        .map_err(dbus_error)?;
    reply.body().deserialize().map_err(dbus_error)
}

#[cfg(target_os = "linux")]
async fn call_udisks_void<B>(
    conn: &zbus::Connection,
    path: &str,
    iface: &str,
    method: &str,
    body: &B,
) -> Result<(), MountError>
where
    B: serde::ser::Serialize + zbus::zvariant::DynamicType,
{
    conn.call_method(Some(UDISKS_DEST), path, Some(iface), method, body)
        .await
        .map_err(dbus_error)?;
    Ok(())
}

#[cfg(target_os = "linux")]
async fn managed_objects(conn: &zbus::Connection) -> Result<zbus::fdo::ManagedObjects, MountError> {
    call_udisks(
        conn,
        UDISKS_ROOT,
        "org.freedesktop.DBus.ObjectManager",
        "GetManagedObjects",
        &(),
    )
    .await
}

#[cfg(target_os = "linux")]
async fn mount_object(
    conn: &zbus::Connection,
    obj: &OwnedObjectPath,
) -> Result<PathBuf, MountError> {
    let options = auth_options();
    let mount_path: String =
        call_udisks(conn, obj.as_str(), IFACE_FILESYSTEM, "Mount", &(&options,)).await?;
    Ok(PathBuf::from(mount_path))
}

#[cfg(target_os = "linux")]
async fn unmount_object(
    conn: &zbus::Connection,
    obj: &OwnedObjectPath,
    force: bool,
) -> Result<(), MountError> {
    let mut options = auth_options();
    if force {
        options.insert("force", Variant::from(true));
    }
    call_udisks_void(
        conn,
        obj.as_str(),
        IFACE_FILESYSTEM,
        "Unmount",
        &(&options,),
    )
    .await
}

#[cfg(target_os = "linux")]
async fn delete_loop_object(
    conn: &zbus::Connection,
    loop_path: &OwnedObjectPath,
) -> Result<(), MountError> {
    let options = auth_options();
    call_udisks_void(conn, loop_path.as_str(), IFACE_LOOP, "Delete", &(&options,)).await
}

/// Unmounts every mounted member of `loop_path`, then frees the loop device
/// itself: a loop device goes away only once nothing on it is mounted.
#[cfg(target_os = "linux")]
async fn detach_loop_object(
    conn: &zbus::Connection,
    objects: &zbus::fdo::ManagedObjects,
    loop_path: &OwnedObjectPath,
    force: bool,
) -> Result<(), MountError> {
    for member in loop_members(objects, loop_path) {
        let points = object_mount_points(objects, &member);
        if points.is_empty() {
            continue;
        }
        if let Err(err) = unmount_object(conn, &member, force).await {
            if !force {
                return Err(err);
            }
            // a busy filesystem refuses the forced unmount too; a lazy
            // unmount detaches it from the namespace all the same
            for point in points {
                lazy_umount(&point)?;
            }
        }
    }

    delete_loop_object(conn, loop_path).await
}

/// Decode a NUL-terminated UDisks2 byte array (`ay`) into a filesystem path.
#[cfg(any(target_os = "linux", test))]
fn decode_c_path(bytes: &[u8]) -> Option<PathBuf> {
    let slice = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
    if slice.is_empty() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        Some(PathBuf::from(OsStr::from_bytes(slice)))
    }
    #[cfg(not(unix))]
    {
        Some(PathBuf::from(String::from_utf8_lossy(slice).into_owned()))
    }
}

#[cfg(target_os = "linux")]
fn iface_props<'a>(
    objects: &'a zbus::fdo::ManagedObjects,
    path: &OwnedObjectPath,
    iface_name: &str,
) -> Option<&'a HashMap<String, OwnedVariant>> {
    let ifaces = objects.get(path)?;
    ifaces
        .iter()
        .find(|(name, _)| name.as_str() == iface_name)
        .map(|(_, props)| props)
}

#[cfg(target_os = "linux")]
fn prop_c_path(
    props: &HashMap<String, OwnedVariant>,
    key: &str,
) -> Option<PathBuf> {
    let val = props.get(key)?;
    let bytes = Vec::<u8>::try_from(val.clone()).ok()?;
    decode_c_path(&bytes)
}

#[cfg(target_os = "linux")]
fn prop_c_paths(
    props: &HashMap<String, OwnedVariant>,
    key: &str,
) -> Vec<PathBuf> {
    let Some(val) = props.get(key) else {
        return Vec::new();
    };
    Vec::<Vec<u8>>::try_from(val.clone())
        .map(|items| {
            items
                .into_iter()
                .filter_map(|bytes| decode_c_path(&bytes))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn prop_bool(
    props: &HashMap<String, OwnedVariant>,
    key: &str,
) -> Option<bool> {
    bool::try_from(props.get(key)?.clone()).ok()
}

#[cfg(target_os = "linux")]
fn prop_string(
    props: &HashMap<String, OwnedVariant>,
    key: &str,
) -> Option<String> {
    String::try_from(props.get(key)?.clone()).ok()
}

#[cfg(target_os = "linux")]
fn prop_object_path(
    props: &HashMap<String, OwnedVariant>,
    key: &str,
) -> Option<OwnedObjectPath> {
    let val = props.get(key)?;
    OwnedObjectPath::try_from(val.clone()).ok()
}

#[cfg(target_os = "linux")]
fn prop_object_paths(
    props: &HashMap<String, OwnedVariant>,
    key: &str,
) -> Vec<OwnedObjectPath> {
    let Some(val) = props.get(key) else {
        return Vec::new();
    };
    Vec::<OwnedObjectPath>::try_from(val.clone()).unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn object_mount_points(
    objects: &zbus::fdo::ManagedObjects,
    path: &OwnedObjectPath,
) -> Vec<PathBuf> {
    let Some(props) = iface_props(objects, path, IFACE_FILESYSTEM) else {
        return Vec::new();
    };
    prop_c_paths(props, "MountPoints")
}

/// Every object belonging to `loop_path` (the loop device itself and its
/// partitions), sorted by object path.
#[cfg(target_os = "linux")]
fn loop_members(
    objects: &zbus::fdo::ManagedObjects,
    loop_path: &OwnedObjectPath,
) -> Vec<OwnedObjectPath> {
    let mut members = Vec::new();
    let mut push_unique = |candidate: OwnedObjectPath| {
        if !members.contains(&candidate) {
            members.push(candidate);
        }
    };

    if iface_props(objects, loop_path, IFACE_FILESYSTEM).is_some() {
        push_unique(loop_path.clone());
    }
    if let Some(table_props) = iface_props(objects, loop_path, IFACE_PARTITION_TABLE) {
        for part in prop_object_paths(table_props, "Partitions") {
            push_unique(part);
        }
    }
    for (obj_path, ifaces) in objects {
        if let Some(part_props) = ifaces
            .iter()
            .find(|(name, _)| name.as_str() == IFACE_PARTITION)
            .map(|(_, props)| props)
            && prop_object_path(part_props, "Table").as_ref() == Some(loop_path)
        {
            push_unique(obj_path.clone());
        }
    }

    members.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    members
}

#[cfg(target_os = "linux")]
fn fs_members(
    objects: &zbus::fdo::ManagedObjects,
    loop_path: &OwnedObjectPath,
) -> Vec<OwnedObjectPath> {
    loop_members(objects, loop_path)
        .into_iter()
        .filter(|path| iface_props(objects, path, IFACE_FILESYSTEM).is_some())
        .collect()
}

#[cfg(target_os = "linux")]
fn find_loops_for_source(
    objects: &zbus::fdo::ManagedObjects,
    source: &Path,
) -> Vec<OwnedObjectPath> {
    let mut loops = Vec::new();
    for obj_path in objects.keys() {
        let Some(loop_props) = iface_props(objects, obj_path, IFACE_LOOP) else {
            continue;
        };
        if let Some(backing) = prop_c_path(loop_props, "BackingFile")
            && same_device(&backing, source)
        {
            loops.push(obj_path.clone());
        }
    }
    loops.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    loops
}

#[cfg(target_os = "linux")]
fn find_block_by_mount_point(
    objects: &zbus::fdo::ManagedObjects,
    mount_point: &Path,
) -> Option<OwnedObjectPath> {
    objects.keys().find_map(|obj_path| {
        object_mount_points(objects, obj_path)
            .iter()
            .any(|mp| mp == mount_point)
            .then(|| obj_path.clone())
    })
}

#[cfg(target_os = "linux")]
fn find_block_by_device(
    objects: &zbus::fdo::ManagedObjects,
    device: &Path,
) -> Option<OwnedObjectPath> {
    objects.keys().find_map(|obj_path| {
        let props = iface_props(objects, obj_path, IFACE_BLOCK)?;
        let matches = prop_c_path(props, "Device").is_some_and(|p| same_device(&p, device))
            || prop_c_path(props, "PreferredDevice").is_some_and(|p| same_device(&p, device))
            || prop_c_paths(props, "Symlinks")
                .iter()
                .any(|p| same_device(p, device));
        matches.then(|| obj_path.clone())
    })
}

#[cfg(target_os = "linux")]
fn parent_loop_of(
    objects: &zbus::fdo::ManagedObjects,
    obj_path: &OwnedObjectPath,
) -> Option<OwnedObjectPath> {
    if iface_props(objects, obj_path, IFACE_LOOP).is_some() {
        return Some(obj_path.clone());
    }
    let part_props = iface_props(objects, obj_path, IFACE_PARTITION)?;
    let table = prop_object_path(part_props, "Table")?;
    iface_props(objects, &table, IFACE_LOOP).map(|_| table)
}

/// Detaches a mounted filesystem from the namespace without waiting for it to
/// become idle.
#[cfg(target_os = "linux")]
fn lazy_umount(mount_point: &Path) -> Result<(), MountError> {
    run(command("umount").arg("-l").arg(mount_point))?;
    Ok(())
}

/// The `fusermount` family helper, which unmounts the FUSE mounts `umount`
/// refuses: `fusermount3` when present, `fusermount` otherwise.
#[cfg(target_os = "linux")]
fn fusermount(
    mount_point: &Path,
    force: bool,
) -> Option<Command> {
    let tool = ["fusermount3", "fusermount"]
        .into_iter()
        .find(|tool| has(tool))?;

    let mut fusermount = command(tool);
    fusermount
        .arg(if force { "-uz" } else { "-u" })
        .arg(mount_point);
    Some(fusermount)
}

/// Whether a tool's complaint means the mount point was not mounted at all.
#[cfg(target_os = "linux")]
fn not_mounted(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("not mounted") || error.contains("not found in /etc/mtab")
}

#[cfg(target_os = "linux")]
fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    command
}

/// Runs `command` and returns its stdout, or its diagnostic and exit code.
#[cfg(target_os = "linux")]
fn run(command: &mut Command) -> Result<String, MountError> {
    let output = command.output().map_err(|err| {
        MountError::msg(format!(
            "{}: {err}",
            command.get_program().to_string_lossy()
        ))
    })?;

    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    Err(output_error(&output))
}
