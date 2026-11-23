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
use cba::broc::has;

#[cfg(target_os = "macos")]
use super::{MountError, extract_process_error};

/// Extensions [`supported`] accepts; `hdiutil` treats all of them as disk
/// images and mounts them if the filesystem inside is one macOS knows.
#[cfg(any(target_os = "macos", test))]
pub(super) fn is_image_extension(path: &Path) -> bool {
    const EXTENSIONS: [&str; 6] = ["dmg", "iso", "img", "image", "cdr", "toast"];

    path.extension().is_some_and(|ext| {
        EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// Whether `path` is a disk image this backend can mount: a known extension and
/// `hdiutil` on `PATH`.
#[cfg(target_os = "macos")]
pub fn supported(path: &Path) -> bool {
    is_image_extension(path) && has("hdiutil")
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
        return Err(failure(&output));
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
    run(diskutil().args(["list", "-plist", "external"]))
        .map(|report| parse_diskutil_whole_disks(&report))
        .unwrap_or_default()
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

/// Diagnostic message and exit code from a failed mount helper invocation.
#[cfg(target_os = "macos")]
fn failure(output: &std::process::Output) -> MountError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    extract_process_error(&stderr, &stdout, output.status)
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
    Err(failure(&output))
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
            let points: Vec<PathBuf> = mount_points_from_plist(image)
                .into_iter()
                .filter(|point| !point.as_os_str().is_empty())
                .collect();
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
            let points: Vec<PathBuf> = mount_points_from_plist(image)
                .into_iter()
                .filter(|point| !point.as_os_str().is_empty())
                .collect();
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
    fn image_extensions_are_recognized_case_insensitively() {
        assert!(is_image_extension(Path::new("A.dmg")));
        assert!(is_image_extension(Path::new("A.ISO")));
        assert!(is_image_extension(Path::new("disc.toast")));
        assert!(!is_image_extension(Path::new("A.zip")));
        assert!(!is_image_extension(Path::new("README")));
    }

    #[test]
    fn xml_entities_decode_ampersands_last() {
        assert_eq!(unescape_xml("a &amp;lt; b"), "a &lt; b");
        assert_eq!(unescape_xml("plain"), "plain");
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
}
