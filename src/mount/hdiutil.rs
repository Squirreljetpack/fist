//! macOS backend: disk images (`.dmg`, `.iso`, `.img`, `.cdr`, `.toast`) via
//! `hdiutil`.
//!
//! `hdiutil attach` mounts synchronously — it returns only once the filesystem
//! is available — and, without `-mountpoint`, chooses the mount point itself
//! (`/Volumes/<volume name>`, macOS resolving a name that is taken). The
//! `-plist` form of its report names those mount points, and `hdiutil info
//! -plist` reports the same for images that are already attached, whoever
//! attached them.
//!
//! One image may hold more than one mountable volume: `attach` mounts all of
//! them and the report lists one `mount-point` per volume, in report order.
//! That list is returned whole, so the caller decides which volume to enter.
//!
//! Images that prompt on stdin (encrypted images, license agreements) are not
//! supported: stdin is closed for every `hdiutil` invocation, so a prompt fails
//! instead of eating terminal input, and the attach error is reported.

use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
use std::{
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
use cba::broc::has;

#[cfg(target_os = "macos")]
use super::{MountError, output_error};

#[cfg(any(target_os = "macos", test))]
use super::UnmountedVolume;

/// Whether `path` is a disk image this backend can mount: a known extension and
/// `hdiutil` on `PATH`.
#[cfg(target_os = "macos")]
pub fn supported(path: &Path) -> bool {
    super::is_image_extension(path) && has("hdiutil")
}

/// Attaches `source` read-only and returns the mount points `hdiutil` chose,
/// in report order.
#[cfg(target_os = "macos")]
pub fn mount(source: &Path) -> Result<Vec<PathBuf>, MountError> {
    let output = hdiutil()
        .args(["attach", "-readonly", "-nobrowse", "-noautoopen", "-plist"])
        .arg(source)
        .output()
        .map_err(|err| MountError::msg(format!("hdiutil: {err}")))?;

    if !output.status.success() {
        return Err(output_error(&output));
    }

    let report = String::from_utf8_lossy(&output.stdout);
    let points = mount_points_from_plist(&report);
    if points.is_empty() {
        return Err(MountError::msg("hdiutil mounted nothing"));
    }
    Ok(points)
}

/// Where `source` is already mounted, if it is: the answer covers images this
/// process never attached, which would otherwise attach a second copy.
#[cfg(target_os = "macos")]
pub fn attached_at(source: &Path) -> Option<Vec<PathBuf>> {
    let output = hdiutil().args(["info", "-plist"]).output().ok()?;
    if !output.status.success() {
        return None;
    }

    let report = String::from_utf8_lossy(&output.stdout);
    mount_points_from_info(&report, source)
}

/// Detaches `mount_point`, or, with `force`, the image at `source`, reporting
/// whether there was anything to detach.
///
/// A mount point that is still there names the volume to detach. Forcing also
/// covers a row whose mount points are gone: `hdiutil info` still names the
/// whole disks of the image behind `source`, and detaching those frees the
/// image.
#[cfg(target_os = "macos")]
pub fn detach_row(
    mount_point: Option<&Path>,
    source: &Path,
    force: bool,
) -> Result<bool, MountError> {
    let mut point_err = None;
    if let Some(mount_point) = mount_point {
        match detach_point(mount_point, force) {
            Ok(()) => return Ok(true),
            Err(err) if !force => {
                return if not_mounted(&err.message) {
                    Ok(false)
                } else {
                    Err(err)
                };
            }
            Err(err) => {
                if !not_mounted(&err.message) {
                    point_err = Some(err);
                }
            }
        }
    }

    if !force {
        return Ok(false);
    }

    let entries = run(hdiutil().args(["info", "-plist"]))
        .map(|report| dev_entries_for_source(&report, source))
        .unwrap_or_default();
    let disks = whole_disks(&entries);
    if disks.is_empty() {
        return match point_err {
            Some(err) => Err(err),
            None => Ok(false),
        };
    }

    for disk in disks {
        run(hdiutil().args(["detach", "-force", "-quiet"]).arg(&disk))?;
    }
    Ok(true)
}

/// Every attached image with its mount points, in report order; an image
/// without a mounted volume is left out.
#[cfg(target_os = "macos")]
pub fn all_attached_images() -> Vec<(PathBuf, Vec<PathBuf>)> {
    run(hdiutil().args(["info", "-plist"]))
        .map(|report| all_images_from_info(&report))
        .unwrap_or_default()
}

/// The whole disks of the external devices `diskutil` reports, as `/dev/disk*`
/// device paths.
#[cfg(target_os = "macos")]
pub fn external_devices() -> Vec<PathBuf> {
    external_list()
        .map(|report| parse_diskutil_whole_disks(&report))
        .unwrap_or_default()
}

/// Every unmounted filesystem on an external disk, sorted by device node, or
/// `None` when `diskutil` cannot answer.
///
/// `diskutil list -plist external` reports the disks the volume monitor shows,
/// mounted or not; a mounted slice keeps coming from the mount table, so only
/// slices with no mount point are returned here. An APFS container is replaced
/// by the volumes it carries, which are what `diskutil mount` takes.
#[cfg(target_os = "macos")]
pub fn unmounted_volumes() -> Option<Vec<UnmountedVolume>> {
    external_list().map(|report| unmounted_from_list(&report))
}

/// How long a `diskutil list` report is reused: [`external_devices`] and
/// [`unmounted_volumes`] read the same report in one discovery pass, and every
/// `diskutil` call round-trips `diskmanagementd`.
#[cfg(target_os = "macos")]
const LIST_TTL: Duration = Duration::from_secs(1);

/// The `diskutil list -plist external` report, reused for [`LIST_TTL`].
#[cfg(target_os = "macos")]
fn external_list() -> Option<String> {
    static CACHE: LazyLock<Mutex<(Option<Instant>, Option<String>)>> =
        LazyLock::new(|| Mutex::new((None, None)));

    let mut cache = CACHE.lock().unwrap_or_else(|poison| poison.into_inner());
    if matches!(&*cache, (Some(at), _) if at.elapsed() < LIST_TTL) {
        return cache.1.clone();
    }
    let report = run(diskutil().args(["list", "-plist", "external"])).ok();
    *cache = (Some(Instant::now()), report.clone());
    report
}

/// Mounts the filesystem on the external `device` and returns the mount point
/// `diskutil` chose.
#[cfg(target_os = "macos")]
pub fn mount_external(device: &Path) -> Result<Vec<PathBuf>, MountError> {
    run(diskutil().arg("mount").arg(device))?;

    let report = run(diskutil().args(["info", "-plist"]).arg(device))?;
    let point = report
        .split("<key>MountPoint</key>")
        .nth(1)
        .and_then(plist_string)
        .filter(|point| !point.is_empty());

    match point {
        Some(point) => Ok(vec![PathBuf::from(point)]),
        None => Err(MountError::msg(format!(
            "diskutil mounted nothing for {}",
            device.display()
        ))),
    }
}

/// Unmounts the filesystem at `mount_point`, which belongs to an external
/// device rather than to an image this backend attached.
#[cfg(target_os = "macos")]
pub fn unmount_external(
    mount_point: &Path,
    force: bool,
) -> Result<bool, MountError> {
    unmount_point(mount_point, force)
}

/// Unmounts the filesystem at `mount_point`, which belongs to a remote or FUSE
/// mount rather than to a local device: `diskutil` first, then a forced
/// `umount` for what `diskutil` does not manage.
#[cfg(target_os = "macos")]
pub fn unmount_remote(
    mount_point: &Path,
    force: bool,
) -> Result<bool, MountError> {
    match unmount_point(mount_point, force) {
        Ok(unmounted) => Ok(unmounted),
        Err(_) if force => {
            let mut umount = command("umount");
            umount.arg("-f").arg(mount_point);
            match run(&mut umount) {
                Ok(_) => Ok(true),
                Err(err) if not_mounted(&err.message) => Ok(false),
                Err(err) => Err(err),
            }
        }
        Err(err) => Err(err),
    }
}

/// `hdiutil` with stdin closed, so an image needing a passphrase or a license
/// agreement fails rather than prompting into the terminal.
#[cfg(target_os = "macos")]
fn hdiutil() -> std::process::Command {
    let mut hdiutil = std::process::Command::new("hdiutil");
    hdiutil.stdin(std::process::Stdio::null());
    hdiutil
}

/// `diskutil` with stdin closed: it never needs an answer either.
#[cfg(target_os = "macos")]
fn diskutil() -> std::process::Command {
    let mut diskutil = std::process::Command::new("diskutil");
    diskutil.stdin(std::process::Stdio::null());
    diskutil
}

/// An arbitrary tool with stdin closed, so a prompt cannot read the terminal.
#[cfg(target_os = "macos")]
fn command(program: &str) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command.stdin(std::process::Stdio::null());
    command
}

/// Runs `command` and returns its stdout, or its diagnostic and exit code.
#[cfg(target_os = "macos")]
fn run(command: &mut std::process::Command) -> Result<String, MountError> {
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

/// Detaches the volume at `mount_point`, forcibly when asked.
#[cfg(target_os = "macos")]
fn detach_point(
    mount_point: &Path,
    force: bool,
) -> Result<(), MountError> {
    let mut detach = hdiutil();
    detach.arg("detach");
    if force {
        detach.arg("-force");
    }
    detach.arg("-quiet").arg(mount_point);
    run(&mut detach)?;
    Ok(())
}

/// Unmounts `mount_point` through `diskutil`, reporting whether there was
/// anything mounted there.
#[cfg(target_os = "macos")]
fn unmount_point(
    mount_point: &Path,
    force: bool,
) -> Result<bool, MountError> {
    let mut unmount = diskutil();
    unmount.arg("unmount");
    if force {
        unmount.arg("force");
    }
    unmount.arg(mount_point);

    match run(&mut unmount) {
        Ok(_) => Ok(true),
        Err(err) if not_mounted(&err.message) => Ok(false),
        Err(err) => Err(err),
    }
}

/// Whether a tool's complaint means the volume was not mounted or attached at
/// all.
#[cfg(target_os = "macos")]
fn not_mounted(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    [
        "not mounted",
        "no such file",
        "unable to find disk",
        "could not find disk",
    ]
    .iter()
    .any(|hint| error.contains(hint))
}

/// The whole disks behind `entries`, deduplicated: `/dev/disk4s2` names a slice
/// of `/dev/disk4`, and detaching the disk takes all its slices down.
#[cfg(target_os = "macos")]
fn whole_disks(entries: &[PathBuf]) -> Vec<PathBuf> {
    let mut disks: Vec<PathBuf> = Vec::new();
    for disk in entries.iter().map(|entry| whole_disk(entry)) {
        if !disks.contains(&disk) {
            disks.push(disk);
        }
    }
    disks
}

/// The whole disk a `dev-entry` belongs to, itself when it already names one.
#[cfg(target_os = "macos")]
fn whole_disk(entry: &Path) -> PathBuf {
    let Some(name) = entry.file_name().and_then(|name| name.to_str()) else {
        return entry.to_path_buf();
    };
    let Some(rest) = name.strip_prefix("disk") else {
        return entry.to_path_buf();
    };

    match rest.split_once('s') {
        // a slice, i.e. `disk4s2`, whose disk is `disk4`
        Some((disk, slice))
            if !slice.is_empty() && slice.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            Path::new("/dev").join(format!("disk{disk}"))
        }
        _ => entry.to_path_buf(),
    }
}

/// Every `mount-point` in `hdiutil attach`'s report, in report order: one per
/// mounted volume, so a single-volume image yields one.
#[cfg(any(target_os = "macos", test))]
fn mount_points_from_plist(report: &str) -> Vec<PathBuf> {
    report
        .split("<key>mount-point</key>")
        .skip(1)
        .filter_map(plist_string)
        .map(PathBuf::from)
        .filter(|point| !point.as_os_str().is_empty())
        .collect()
}

/// The mount points of the already-attached `source` in `hdiutil info`'s
/// report. The entries of one image precede the next `image-path`, so the
/// `mount-point`s after a matching `image-path` belong to that image; an
/// attached but unmounted image reports an empty one.
#[cfg(any(target_os = "macos", test))]
fn mount_points_from_info(
    report: &str,
    source: &Path,
) -> Option<Vec<PathBuf>> {
    for image in report.split("<key>image-path</key>").skip(1) {
        let Some(path) = plist_string(image) else {
            continue;
        };
        if same_image(Path::new(&path), source) {
            let points = mount_points_from_plist(image);
            return (!points.is_empty()).then_some(points);
        }
    }
    None
}

/// Every attached image and its mount points, in report order; an image
/// without a mounted volume has nothing to show and is left out.
#[cfg(any(target_os = "macos", test))]
fn all_images_from_info(report: &str) -> Vec<(PathBuf, Vec<PathBuf>)> {
    report
        .split("<key>image-path</key>")
        .skip(1)
        .filter_map(|image| {
            let path = PathBuf::from(plist_string(image)?);
            let points = mount_points_from_plist(image);
            (!points.is_empty()).then_some((path, points))
        })
        .collect()
}

/// The `dev-entry` device nodes of the attached `source` in `hdiutil info`'s
/// report, for detaching an image whose mount points are already gone.
#[cfg(any(target_os = "macos", test))]
fn dev_entries_for_source(
    report: &str,
    source: &Path,
) -> Vec<PathBuf> {
    let mut entries = Vec::new();
    for image in report.split("<key>image-path</key>").skip(1) {
        let Some(path) = plist_string(image) else {
            continue;
        };
        if same_image(Path::new(&path), source) {
            entries.extend(dev_entries(image));
        }
    }
    entries
}

/// Every `dev-entry` of a plist fragment, in report order.
#[cfg(any(target_os = "macos", test))]
fn dev_entries(fragment: &str) -> Vec<PathBuf> {
    fragment
        .split("<key>dev-entry</key>")
        .skip(1)
        .filter_map(plist_string)
        .map(PathBuf::from)
        .filter(|entry| !entry.as_os_str().is_empty())
        .collect()
}

/// The external whole disks of a `diskutil list -plist external` report, as
/// `/dev/disk*` device paths.
#[cfg(any(target_os = "macos", test))]
fn parse_diskutil_whole_disks(plist: &str) -> Vec<PathBuf> {
    let Some((_, tail)) = plist.split_once("<key>WholeDisks</key>") else {
        return Vec::new();
    };
    let Some((_, tail)) = tail.split_once("<array>") else {
        return Vec::new();
    };
    let whole = tail.split_once("</array>").map_or(tail, |(whole, _)| whole);

    whole
        .split("<string>")
        .skip(1)
        .filter_map(|fragment| fragment.split_once("</string>"))
        .map(|(disk, _)| unescape_xml(disk))
        .filter(|disk| !disk.is_empty())
        .map(|disk| Path::new("/dev").join(disk))
        .collect()
}

/// The unmounted volumes of a `diskutil list -plist external` report, sorted by
/// device node.
///
/// `fs_type` is the slice's `Content` (`Apple_HFS`, `Microsoft Basic Data`, …):
/// the report carries no filesystem type per volume.
#[cfg(any(target_os = "macos", test))]
fn unmounted_from_list(plist: &str) -> Vec<UnmountedVolume> {
    let mut volumes: Vec<UnmountedVolume> = Vec::new();
    for disk in plist_dict_list(plist, "AllDisksAndPartitions") {
        // a disk without a partition map carries the filesystem itself
        if plist_array_value(disk, "Partitions").is_none() {
            volumes.extend(unmounted_in_partition(disk));
        }
        for partition in plist_dict_list(disk, "Partitions") {
            volumes.extend(unmounted_in_partition(partition));
        }
    }
    volumes.sort_by(|a, b| a.device.cmp(&b.device));
    volumes.dedup_by(|a, b| a.device == b.device);
    volumes
}

/// The unmounted volumes one partition carries: an APFS container is replaced
/// by the volumes inside it, which are the mountable unit.
#[cfg(any(target_os = "macos", test))]
fn unmounted_in_partition(partition: &str) -> Vec<UnmountedVolume> {
    if let Some(apfs) = plist_array_value(partition, "APFSVolumes") {
        return plist_dict_list(apfs, "")
            .into_iter()
            .filter_map(volume_from_dict)
            .collect();
    }
    volume_from_dict(partition).into_iter().collect()
}

/// A filesystem to mount by device, unless the entry is mounted already, not a
/// filesystem, or an APFS volume with a role no one mounts by hand.
#[cfg(any(target_os = "macos", test))]
fn volume_from_dict(dict: &str) -> Option<UnmountedVolume> {
    let device = plist_string_value(dict, "DeviceIdentifier")?;
    if device.is_empty()
        || !plist_string_value(dict, "MountPoint")
            .unwrap_or_default()
            .is_empty()
    {
        return None;
    }
    let content = plist_string_value(dict, "Content").unwrap_or_default();
    if content.is_empty() || content == "EFI" || content.ends_with("_partition_scheme") {
        return None;
    }
    if let Some(roles) = plist_array_value(dict, "Roles") {
        if plist_strings(roles)
            .iter()
            .any(|role| SYSTEM_VOLUME_ROLES.contains(&role.as_str()))
        {
            return None;
        }
    }
    Some(UnmountedVolume {
        device: Path::new("/dev").join(device),
        label: plist_string_value(dict, "VolumeName").unwrap_or_default(),
        fs_type: content,
    })
}

/// APFS volume roles the system owns: mounting one by hand is never useful.
#[cfg(any(target_os = "macos", test))]
const SYSTEM_VOLUME_ROLES: [&str; 7] = [
    "Preboot",
    "Recovery",
    "VM",
    "Hardware",
    "iSCPreboot",
    "xart",
    "Update",
];

/// The text after `<key>key</key>`, leading whitespace trimmed.
///
/// Only the first occurrence of `key` is read, wherever it sits: callers pass
/// the dict they care about, and an APFS container is split into its volumes
/// before its own keys are read.
#[cfg(any(target_os = "macos", test))]
fn plist_value_start<'a>(
    dict: &'a str,
    key: &str,
) -> Option<&'a str> {
    let needle = format!("<key>{key}</key>");
    let at = dict.find(&needle)? + needle.len();
    Some(dict[at..].trim_start())
}

/// The `<string>` value after `key` in a plist dict, entity-decoded.
#[cfg(any(target_os = "macos", test))]
fn plist_string_value(
    dict: &str,
    key: &str,
) -> Option<String> {
    let after = plist_value_start(dict, key)?;
    let (value, _) = after.strip_prefix("<string>")?.split_once("</string>")?;
    Some(unescape_xml(value))
}

/// The inner text of the `<array>` after `key` in a plist dict, empty for
/// `<array/>`.
#[cfg(any(target_os = "macos", test))]
fn plist_array_value<'a>(
    dict: &'a str,
    key: &str,
) -> Option<&'a str> {
    let after = plist_value_start(dict, key)?;
    if after.starts_with("<array/>") {
        return Some("");
    }
    plist_region(after, "array")
}

/// The `<string>` entries of a plist array, entity-decoded.
#[cfg(any(target_os = "macos", test))]
fn plist_strings(array: &str) -> Vec<String> {
    array
        .split("<string>")
        .skip(1)
        .filter_map(|fragment| fragment.split_once("</string>"))
        .map(|(value, _)| unescape_xml(value))
        .collect()
}

/// The dicts of the `<array>` after `key`; with an empty `key`, the dicts of
/// `dict` itself.
#[cfg(any(target_os = "macos", test))]
fn plist_dict_list<'a>(
    dict: &'a str,
    key: &str,
) -> Vec<&'a str> {
    let array = if key.is_empty() {
        dict
    } else {
        match plist_array_value(dict, key) {
            Some(array) => array,
            None => return Vec::new(),
        }
    };
    plist_dict_blocks(array)
}

/// The top-level `<dict>` blocks of an array body, in report order.
#[cfg(any(target_os = "macos", test))]
fn plist_dict_blocks(array: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut cursor = 0;
    while let Some(at) = array[cursor..].find("<dict>") {
        let start = cursor + at;
        let Some(region) = plist_region(&array[start..], "dict") else {
            break;
        };
        blocks.push(region);
        cursor = start + "<dict>".len() + region.len() + "</dict>".len();
    }
    blocks
}

/// The inner text of the first `<tag>` in `text`, nested occurrences of the
/// same tag balanced.
#[cfg(any(target_os = "macos", test))]
fn plist_region<'a>(
    text: &'a str,
    tag: &str,
) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let mut depth = 1usize;
    let mut cursor = start;
    while depth > 0 {
        let next_open = text[cursor..].find(&open).map(|at| cursor + at);
        let next_close = text[cursor..].find(&close).map(|at| cursor + at)?;
        match next_open {
            Some(at) if at < next_close => {
                depth += 1;
                cursor = at + open.len();
            }
            _ if depth == 1 => return Some(&text[start..next_close]),
            _ => {
                depth -= 1;
                cursor = next_close + close.len();
            }
        }
    }
    None
}

/// Whether a reported image path names `source`, directly or resolved.
#[cfg(any(target_os = "macos", test))]
fn same_image(
    reported: &Path,
    source: &Path,
) -> bool {
    reported == source
        || matches!(
            (reported.canonicalize(), source.canonicalize()),
            (Ok(reported), Ok(source)) if reported == source
        )
}

/// First `<string>` value in a plist fragment, entity-decoded.
#[cfg(any(target_os = "macos", test))]
fn plist_string(fragment: &str) -> Option<String> {
    let (_, tail) = fragment.split_once("<string>")?;
    let (value, _) = tail.split_once("</string>")?;
    Some(unescape_xml(value))
}

/// Decodes the XML entity references a plist uses in string values. `&amp;` is
/// decoded last so that `&amp;lt;` becomes `&lt;` text rather than `<`.
#[cfg(any(target_os = "macos", test))]
fn unescape_xml(value: &str) -> String {
    if !value.contains('&') {
        return value.to_string();
    }
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attach_report_lists_every_volume() {
        let report = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>system-entities</key>
	<array>
		<dict>
			<key>dev-entry</key>
			<string>/dev/disk4s1</string>
			<key>potentially-mountable</key>
			<true/>
			<key>mount-point</key>
			<string>/Volumes/My &amp; Your Install</string>
		</dict>
		<dict>
			<key>dev-entry</key>
			<string>/dev/disk4s2</string>
			<key>mount-point</key>
			<string>/Volumes/Second &lt;Volume&gt;</string>
		</dict>
	</array>
</dict>
</plist>
"#;

        assert_eq!(
            mount_points_from_plist(report),
            vec![
                PathBuf::from("/Volumes/My & Your Install"),
                PathBuf::from("/Volumes/Second <Volume>"),
            ]
        );
    }

    #[test]
    fn attach_report_without_a_mounted_volume_is_empty() {
        let report =
            r#"<plist version="1.0"><dict><key>system-entities</key><array/></dict></plist>"#;

        assert!(mount_points_from_plist(report).is_empty());
    }

    #[test]
    fn attached_image_resolves_to_all_its_volumes() {
        let report = r#"<plist version="1.0">
<dict>
	<key>images</key>
	<array>
		<dict>
			<key>image-path</key>
			<string>/Users/me/other.dmg</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>mount-point</key>
					<string>/Volumes/Other</string>
				</dict>
			</array>
		</dict>
		<dict>
			<key>image-path</key>
			<string>/Users/me/Two &amp; More.dmg</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk5s1</string>
					<key>mount-point</key>
					<string>/Volumes/First</string>
				</dict>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk5s2</string>
					<key>mount-point</key>
					<string>/Volumes/Second</string>
				</dict>
			</array>
		</dict>
		<dict>
			<key>image-path</key>
			<string>/Users/me/not-mounted.dmg</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk6</string>
					<key>mount-point</key>
					<string></string>
				</dict>
			</array>
		</dict>
	</array>
</dict>
</plist>
"#;

        assert_eq!(
            mount_points_from_info(report, Path::new("/Users/me/Two & More.dmg")),
            Some(vec![
                PathBuf::from("/Volumes/First"),
                PathBuf::from("/Volumes/Second"),
            ])
        );
        assert_eq!(
            mount_points_from_info(report, Path::new("/Users/me/not-mounted.dmg")),
            None
        );
        assert_eq!(
            mount_points_from_info(report, Path::new("/Users/me/absent.dmg")),
            None
        );
    }

    #[test]
    fn info_report_lists_every_attached_image() {
        let report = r#"<plist version="1.0">
<dict>
	<key>images</key>
	<array>
		<dict>
			<key>image-path</key>
			<string>/Users/me/Tools.dmg</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk4s1</string>
					<key>mount-point</key>
					<string>/Volumes/Tools</string>
				</dict>
			</array>
		</dict>
		<dict>
			<key>image-path</key>
			<string>/Users/me/ejected.dmg</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk5</string>
				</dict>
			</array>
		</dict>
		<dict>
			<key>image-path</key>
			<string>/Users/me/Two &amp; More.dmg</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk6s1</string>
					<key>mount-point</key>
					<string>/Volumes/First</string>
				</dict>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk6s2</string>
					<key>mount-point</key>
					<string>/Volumes/Second</string>
				</dict>
			</array>
		</dict>
	</array>
</dict>
</plist>
"#;

        assert_eq!(
            all_images_from_info(report),
            vec![
                (
                    PathBuf::from("/Users/me/Tools.dmg"),
                    vec![PathBuf::from("/Volumes/Tools")],
                ),
                (
                    PathBuf::from("/Users/me/Two & More.dmg"),
                    vec![
                        PathBuf::from("/Volumes/First"),
                        PathBuf::from("/Volumes/Second"),
                    ],
                ),
            ]
        );
        assert!(all_images_from_info("<plist><dict/></plist>").is_empty());
    }

    #[test]
    fn image_dev_entries_are_found_by_source() {
        let report = r#"<plist version="1.0">
<dict>
	<key>images</key>
	<array>
		<dict>
			<key>image-path</key>
			<string>/Users/me/Tools.dmg</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk4</string>
				</dict>
			</array>
		</dict>
		<dict>
			<key>image-path</key>
			<string>/Users/me/Two.dmg</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk5s1</string>
				</dict>
				<dict>
					<key>dev-entry</key>
					<string>/dev/disk5s2</string>
				</dict>
			</array>
		</dict>
	</array>
</dict>
</plist>
"#;

        assert_eq!(
            dev_entries_for_source(report, Path::new("/Users/me/Two.dmg")),
            vec![PathBuf::from("/dev/disk5s1"), PathBuf::from("/dev/disk5s2"),]
        );
        assert_eq!(
            dev_entries_for_source(report, Path::new("/Users/me/Tools.dmg")),
            vec![PathBuf::from("/dev/disk4")]
        );
        assert!(dev_entries_for_source(report, Path::new("/Users/me/absent.dmg")).is_empty());
    }

    #[test]
    fn external_whole_disks_are_read_from_diskutil() {
        let plist = r#"<plist version="1.0">
<dict>
	<key>AllDisks</key>
	<array>
		<string>disk2</string>
		<string>disk2s1</string>
	</array>
	<key>AllDisksAndPartitions</key>
	<array>
		<dict>
			<key>DeviceIdentifier</key>
			<string>disk2</string>
			<key>Partitions</key>
			<array>
				<dict>
					<key>DeviceIdentifier</key>
					<string>disk2s1</string>
				</dict>
			</array>
		</dict>
	</array>
	<key>VolumesFromDisks</key>
	<array/>
	<key>WholeDisks</key>
	<array>
		<string>disk2</string>
		<string>disk3</string>
	</array>
</dict>
</plist>
"#;

        assert_eq!(
            parse_diskutil_whole_disks(plist),
            vec![PathBuf::from("/dev/disk2"), PathBuf::from("/dev/disk3")]
        );
        assert!(parse_diskutil_whole_disks("<plist><dict/></plist>").is_empty());
        assert!(
            parse_diskutil_whole_disks("<plist><dict><key>WholeDisks</key><array/></dict></plist>")
                .is_empty()
        );
    }

    #[test]
    fn unmounted_external_volumes_are_read_from_diskutil() {
        let plist = r#"<plist version="1.0">
<dict>
	<key>AllDisksAndPartitions</key>
	<array>
		<dict>
			<key>Content</key>
			<string>GUID_partition_scheme</string>
			<key>DeviceIdentifier</key>
			<string>disk4</string>
			<key>Partitions</key>
			<array>
				<dict>
					<key>Content</key>
					<string>EFI</string>
					<key>DeviceIdentifier</key>
					<string>disk4s1</string>
				</dict>
				<dict>
					<key>APFSVolumes</key>
					<array>
						<dict>
							<key>Content</key>
							<string>Apple_APFS</string>
							<key>DeviceIdentifier</key>
							<string>disk5s1</string>
							<key>MountPoint</key>
							<string>/Volumes/Macintosh HD</string>
							<key>VolumeName</key>
							<string>Macintosh HD</string>
						</dict>
						<dict>
							<key>Content</key>
							<string>Apple_APFS</string>
							<key>DeviceIdentifier</key>
							<string>disk5s2</string>
							<key>Roles</key>
							<array>
								<string>Data</string>
							</array>
							<key>VolumeName</key>
							<string>Data</string>
						</dict>
						<dict>
							<key>Content</key>
							<string>Apple_APFS</string>
							<key>DeviceIdentifier</key>
							<string>disk5s3</string>
							<key>Roles</key>
							<array>
								<string>Recovery</string>
							</array>
							<key>VolumeName</key>
							<string>Recovery</string>
						</dict>
					</array>
					<key>Content</key>
					<string>Apple_APFS</string>
					<key>DeviceIdentifier</key>
					<string>disk4s2</string>
				</dict>
				<dict>
					<key>Content</key>
					<string>Microsoft Basic Data</string>
					<key>DeviceIdentifier</key>
					<string>disk4s3</string>
					<key>VolumeName</key>
					<string>My Book &amp; More</string>
				</dict>
				<dict>
					<key>Content</key>
					<string>Apple_HFS</string>
					<key>DeviceIdentifier</key>
					<string>disk4s4</string>
					<key>MountPoint</key>
					<string>/Volumes/Archive</string>
					<key>VolumeName</key>
					<string>Archive</string>
				</dict>
			</array>
		</dict>
	</array>
	<key>WholeDisks</key>
	<array>
		<string>disk4</string>
	</array>
</dict>
</plist>
"#;

        assert_eq!(
            unmounted_from_list(plist),
            vec![
                UnmountedVolume {
                    device: PathBuf::from("/dev/disk4s3"),
                    label: "My Book & More".to_string(),
                    fs_type: "Microsoft Basic Data".to_string(),
                },
                UnmountedVolume {
                    device: PathBuf::from("/dev/disk5s2"),
                    label: "Data".to_string(),
                    fs_type: "Apple_APFS".to_string(),
                },
            ]
        );
    }

    #[test]
    fn whole_disk_filesystems_are_listed_but_partition_maps_are_not() {
        let plist = r#"<plist version="1.0">
<dict>
	<key>AllDisksAndPartitions</key>
	<array>
		<dict>
			<key>Content</key>
			<string>Apple_HFS</string>
			<key>DeviceIdentifier</key>
			<string>disk2</string>
			<key>VolumeName</key>
			<string>Backup</string>
		</dict>
		<dict>
			<key>Content</key>
			<string>FDisk_partition_scheme</string>
			<key>DeviceIdentifier</key>
			<string>disk3</string>
			<key>Partitions</key>
			<array>
				<dict>
					<key>Content</key>
					<string>Windows_FAT_32</string>
					<key>DeviceIdentifier</key>
					<string>disk3s1</string>
					<key>VolumeName</key>
					<string>STICK</string>
				</dict>
			</array>
		</dict>
	</array>
</dict>
</plist>
"#;

        assert_eq!(
            unmounted_from_list(plist),
            vec![
                UnmountedVolume {
                    device: PathBuf::from("/dev/disk2"),
                    label: "Backup".to_string(),
                    fs_type: "Apple_HFS".to_string(),
                },
                UnmountedVolume {
                    device: PathBuf::from("/dev/disk3s1"),
                    label: "STICK".to_string(),
                    fs_type: "Windows_FAT_32".to_string(),
                },
            ]
        );
    }

    #[test]
    fn unmounted_volumes_ignore_a_report_without_external_disks() {
        assert!(
            unmounted_from_list(
                "<plist><dict><key>AllDisksAndPartitions</key><array/></dict></plist>"
            )
            .is_empty()
        );
        assert!(unmounted_from_list("<plist><dict/></plist>").is_empty());
    }
}
