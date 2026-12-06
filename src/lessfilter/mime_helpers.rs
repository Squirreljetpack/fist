use std::{fs::File, io::Read, path::Path, str::FromStr};

use mime_guess::Mime;

use crate::lessfilter::InferMode;
use fist_types::FileCategory;

// todo: flesh out the kind using a mime -> fc helper
// wrapper cuz we can't add a param to Mime
#[derive(Default, Debug)]
pub struct Myme {
    // not sure if we want just a simple MimeString here or no
    pub mime: Option<Mime>,
    /// A file category whose method of determination is dependent on the configured [`infer_mode`]:
    /// [`InferMode::FileFormat`]: Attempt to match the file to a catalogue of known types by finding a compatible reader. The mime and category are defined in the catalogue.
    /// [`InferMode::Infer`]: None.
    /// [`InferMode::Guess`]: `None`.
    pub kind: Option<FileCategory>,
}

impl Myme {
    pub fn from_path(
        path: &Path,
        infer_mode: InferMode,
    ) -> Myme {
        // not sure if its faster to do this pre-check
        if path.is_dir() {
            return Myme {
                mime: Mime::from_str("directory/*").ok(),
                kind: None,
            };
        }

        let (mime, kind) = match infer_mode {
            #[cfg(feature = "file-format")]
            InferMode::FileFormat => {
                if let Ok(format) = file_format::FileFormat::from_file(path) {
                    (
                        format.media_type().parse().ok(),
                        Some(FileCategory::from_fileformat(format)),
                    )
                } else {
                    (mime_guess::from_path(path).first(), None)
                }
            }
            #[cfg(feature = "infer")]
            InferMode::Infer => {
                if let Ok(Some(t)) = infer::get_from_path(path) {
                    (t.mime_type().parse().ok(), None)
                } else {
                    (mime_guess::from_path(path).first(), None)
                }
            }
            _ => (mime_guess::from_path(path).first(), None),
        };

        Myme { mime, kind }
    }
}

/// Whether `path` is displayable plain text: UTF-16/UTF-32 BOM, or valid UTF-8
/// without NUL bytes.
///
/// Keep this aligned with what `bat` (`content_inspector`) and the pager accept
/// as text — accepting legacy 8-bit encodings causes binary files without NUL
/// bytes (e.g. uncompressed PDFs) to match `type:text` and fall through to
/// `bat`, which then rejects them as binary.
pub fn is_text_file(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };

    let mut buf = Vec::new();
    if file.take(64 * 1024).read_to_end(&mut buf).is_err() {
        return false;
    }

    // UTF-32 and UTF-16 BOMs legitimately contain NUL bytes.
    if buf.starts_with(b"\xFF\xFE\x00\x00")
        || buf.starts_with(b"\x00\x00\xFE\xFF")
        || buf.starts_with(b"\xFF\xFE")
        || buf.starts_with(b"\xFE\xFF")
    {
        return true;
    }

    if buf.contains(&0) {
        return false;
    }

    match std::str::from_utf8(&buf) {
        Ok(_) => true,
        // Allow an incomplete multi-byte sequence cut off at the 64 KB cap.
        Err(e) => e.error_len().is_none(),
    }
}
