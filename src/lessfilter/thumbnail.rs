use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::cli::paths::{__thumbnails, __tmp, FS_TMP_DIR_ENV};
use crate::lessfilter::application_helper::application_icon_path;
use crate::lessfilter::file_rule::is_application_path;

/// A resolved native thumbnail together with an optional column-width cap
/// (used for application icons so they render at icon size rather than full width).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedThumbnail {
    pub path: PathBuf,
    pub max_w: Option<u8>,
}

/// Remove session-scoped cache subdirectories (`thumbnails`, `application-icons`)
/// and the session temp parent if empty. Safe to call when never created.
pub fn cleanup_session_tmp() {
    if std::env::var_os(FS_TMP_DIR_ENV).is_some_and(|v| !v.is_empty()) {
        return;
    }
    let root = __tmp();
    for subdir in ["thumbnails", "application-icons"] {
        let dir = root.join(subdir);
        match fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("Failed to remove temp subdir {:?}: {e}", dir),
        }
    }
    let _ = fs::remove_dir(root);
}

#[cfg(unix)]
extern "C" fn cleanup_session_tmp_on_exit() {
    cleanup_session_tmp();
}

/// Session temp root to export via `FS_TMP_DIR` to preview subprocesses. Arms a
/// best-effort `atexit` hook so thumbnails are cleaned up even on hard exits.
pub fn session_tmp_for_children() -> String {
    #[cfg(unix)]
    {
        use std::sync::OnceLock;
        static ARMED: OnceLock<()> = OnceLock::new();
        ARMED.get_or_init(|| unsafe {
            libc::atexit(cleanup_session_tmp_on_exit);
        });
    }
    __tmp().to_string_lossy().into_owned()
}

/// Whether `path` names an image the preview pipeline can decode directly, SVG included.
pub fn is_previewable_image(path: &Path) -> bool {
    #[cfg(any(feature = "image-defaults", feature = "image-all"))]
    {
        matchmaker::preview::image::PreviewFormat::from_path(path).is_some()
    }
    #[cfg(not(any(feature = "image-defaults", feature = "image-all")))]
    {
        let _ = path;
        false
    }
}

/// Resolve a thumbnail for `path` using application icons, the session cache,
/// and platform-native thumbnail sources. Returns `None` silently when no
/// thumbnail is available so `ActionExecution::Until` can fall through to a
/// custom action or fallback.
pub fn resolve_native_thumbnail(path: &Path) -> Option<ResolvedThumbnail> {
    if is_application_path(path) {
        return application_icon_path(path).map(|path| ResolvedThumbnail {
            path,
            max_w: Some(16),
        });
    }

    let canonical = fs::canonicalize(path).ok()?;
    let meta = fs::metadata(&canonical).ok()?;
    if !meta.is_file() {
        return None;
    }

    let key = session_cache_key(&canonical, &meta);
    let cache_dir = __thumbnails();
    for ext in ["jpg", "png", "webp"] {
        let cached = cache_dir.join(format!("{key}.{ext}"));
        if fs::metadata(&cached).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return Some(ResolvedThumbnail {
                path: cached,
                max_w: None,
            });
        }
    }

    #[cfg(target_os = "linux")]
    if let Some(xdg) = linux_xdg_thumbnail(&canonical, meta.modified().ok()) {
        return Some(ResolvedThumbnail {
            path: xdg,
            max_w: None,
        });
    }

    #[cfg(target_os = "macos")]
    if let Some(ql) = macos_qlmanage_thumbnail(&canonical, &cache_dir, &key) {
        return Some(ResolvedThumbnail {
            path: ql,
            max_w: None,
        });
    }

    None
}

/// Target session cache path (`<session_tmp>/thumbnails/<key>.jpg`) for `path`,
/// exported via `FS_THUMB_OUT` to fallback custom actions so generated thumbnails
/// are reused by `resolve_native_thumbnail` on subsequent visits.
pub fn session_cache_path(path: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).ok()?;
    let meta = fs::metadata(&canonical).ok()?;
    if !meta.is_file() {
        return None;
    }
    let key = session_cache_key(&canonical, &meta);
    Some(__thumbnails().join(format!("{key}.jpg")))
}

/// Deterministic cache key from `(canonical_path, byte_len, mtime)` so
/// independent `lessfilter` subprocesses hit the same session cache file.
fn session_cache_key(
    canonical: &Path,
    meta: &fs::Metadata,
) -> String {
    let mut buf = Vec::new();
    buf.extend_from_slice(canonical.as_os_str().as_encoded_bytes());
    buf.push(0);
    buf.extend_from_slice(&meta.len().to_le_bytes());
    if let Ok(mtime) = meta.modified()
        && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
    {
        buf.extend_from_slice(&dur.as_secs().to_le_bytes());
        buf.extend_from_slice(&dur.subsec_nanos().to_le_bytes());
    }
    md5_hex(&buf)
}

#[cfg(target_os = "linux")]
fn linux_xdg_thumbnail(
    canonical: &Path,
    source_mtime: Option<SystemTime>,
) -> Option<PathBuf> {
    let uri = file_uri(canonical);
    let digest = md5_hex(uri.as_bytes());
    let base = xdg_thumbnails_dir()?;

    for size in ["x-large", "large", "normal"] {
        let candidate = base.join(size).join(format!("{digest}.png"));
        let Ok(thumb_meta) = fs::metadata(&candidate) else {
            continue;
        };
        if !thumb_meta.is_file() || thumb_meta.len() == 0 {
            continue;
        }
        if let (Some(src_t), Ok(thumb_t)) = (source_mtime, thumb_meta.modified())
            && thumb_t < src_t
        {
            continue;
        }
        return Some(candidate);
    }
    None
}

#[cfg(target_os = "linux")]
fn xdg_thumbnails_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("thumbnails"));
    }
    dirs::home_dir().map(|h| h.join(".cache").join("thumbnails"))
}

/// Format a canonical path as a `file://` URI per the Freedesktop Thumbnail
/// Managing Standard (RFC 3986 percent-encoding on path bytes, preserving `/`).
#[cfg(any(target_os = "linux", test))]
fn file_uri(canonical: &Path) -> String {
    let mut out = String::from("file://");
    for &b in canonical.as_os_str().as_encoded_bytes() {
        let unreserved = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'/' | b'-'
                    | b'_'
                    | b'.'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            );
        if unreserved {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn macos_qlmanage_thumbnail(
    canonical: &Path,
    cache_dir: &Path,
    key: &str,
) -> Option<PathBuf> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    if !cba::broc::has("qlmanage") {
        return None;
    }
    fs::create_dir_all(cache_dir).ok()?;

    let staging = cache_dir.join(format!(".tmp-{}-{}", std::process::id(), fastrand::u64(..)));
    fs::create_dir_all(&staging).ok()?;

    let mut child = Command::new("qlmanage")
        .args(["-t", "-s", "512", "-o"])
        .arg(&staging)
        .arg(canonical)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    // qlmanage can hang indefinitely on unsupported containers (e.g. .mkv).
    let deadline = Instant::now() + Duration::from_millis(800);
    let succeeded = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    let result = succeeded
        .then(|| {
            let generated = fs::read_dir(&staging)
                .ok()?
                .filter_map(Result::ok)
                .map(|e| e.path())
                .find(|p| {
                    p.extension().and_then(|e| e.to_str()) == Some("png")
                        && fs::metadata(p).is_ok_and(|m| m.len() > 0)
                })?;
            let dest = cache_dir.join(format!("{key}.png"));
            fs::rename(&generated, &dest).ok()?;
            Some(dest)
        })
        .flatten();

    let _ = fs::remove_dir_all(&staging);
    result
}

/// RFC 1321 MD5 digest formatted as 32 lowercase hex characters.
fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0): (u32, u32, u32, u32) =
        (0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476);

    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            m[i] = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        }

        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }

        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            use std::fmt::Write;
            let _ = write!(out, "{byte:02x}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn file_uri_encodes_spaces_and_unicode() {
        assert_eq!(
            file_uri(Path::new("/home/u/my video #1.mp4")),
            "file:///home/u/my%20video%20%231.mp4"
        );
    }
}
