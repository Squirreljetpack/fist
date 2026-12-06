//! random utilities

use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};
use std::{cell::OnceCell, fs::File};

use cba::StringError;
use cba::bait::ResultExt;
use cba::bo::map_reader_lines;
use cba::bring::TableBuilder;
#[cfg(not(feature = "extract"))]
use cba::wbog;
use cba::{bo::MapReaderError, bog::BogOkExt, broc::has};
use crossterm::style::Stylize;

pub use super::application_helper::application_has_icon;
use super::env::line_column;
use crate::cli::paths::current_exe;
use crate::lessfilter::action::CommandStrategy;
use crate::lessfilter::mime_helpers::{detect_encoding, is_native};
use crate::pager;

pub fn show_header(path: &Path) {
    // the tty gate is disabled: the header prints on every stdout
    // if !atty::is(atty::Stream::Stdout) {
    println!("{}", path.to_string_lossy().italic().dim());
    println!();
    // }
}

// todo: in-house file -bL
pub fn show_simple_metadata(
    path: &Path,
    first: bool,
) -> bool {
    if path.is_file() {
        if has("file") {
            let mut cmd = Command::new("file");

            // custom extra info
            let _path = path.to_path_buf();

            let join = detect_encoding(path)
                .as_deref()
                .is_some_and(is_native)
                .then_some(std::thread::spawn(move || count_file(_path)));

            let ret = cmd
                .arg("-bL")
                .arg("--")
                .arg(path)
                // .stderr(Stdio::null())
                .output()
                ._ebog();

            if let Some(s) = &ret {
                let s = String::from_utf8_lossy(&s.stdout);
                if !atty::is(atty::Stream::Stdout) && !first {
                    println!("\n");
                }
                print!("{}", s.dim().italic())
            };

            if let Some(join) = join {
                match join.join() {
                    Ok(Ok(counts)) => {
                        let mut table = TableBuilder::new([11, 10, 9])
                            .header(["chars", "words", "lines"])
                            .separator("—".repeat(30).dim().italic())
                            .row(counts)
                            .header_formatter(|s, _| s.dim().italic().to_string())
                            .cell_formatter(|s, _| s.dim().italic().to_string());

                        if ret.is_some() {
                            println!();
                        }
                        table.print()._elog();
                    }
                    _ => {
                        // error
                    }
                }
            }
            ret.is_some_and(|o| o.status.success())
        } else {
            eprintln!("Error: The built-in metadata viewer requires the 'file' program.",);
            false
        }
    } else {
        let mut cmd = Command::new(current_exe());

        cmd.args([
            ":tool", "liza", ":l", //"--no-header",
            "--",
        ])
        .arg(path)
        .status()
        ._ebog()
        .is_some_and(|s| s.success())
    }
}

fn count_file<P: AsRef<Path>>(path: P) -> Result<[usize; 3], MapReaderError<StringError>> {
    let path = path.as_ref();
    let file = File::open(path).prefix(format!("Failed to open {}", path.to_string_lossy()))?;

    let mut chars = 0usize;
    let mut words = 0usize;
    let mut lines = 0usize;
    let mut in_word = false;

    map_reader_lines(
        file,
        |line| {
            lines += 1;

            for c in line.chars() {
                chars += 1;
                if c.is_whitespace() {
                    in_word = false;
                } else if !in_word {
                    in_word = true;
                    words += 1;
                }
            }

            in_word = false;
            Ok(())
        },
        true,
    )?;

    Ok([chars, words, lines])
}

// ----------------- IMAGE ---------------------------------

thread_local! {
    // vs lazycell?
    static VISUAL: OnceCell<Vec<String>> = const { OnceCell::new() };
}

/// Whether `FS_PAGED` is set (the command's stdout is captured by `fs`'s
/// internal pager): swaps image tokens for single-line metadata and hands
/// `extended` off directly to `mm pager`.
pub fn fs_paged() -> bool {
    std::env::var("FS_PAGED").is_ok_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
}

/// Format `{path} (<metadata...>)` in italics on a single line for an image
/// when `FS_PAGED` is enabled.
pub fn format_image_metadata(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();

    #[cfg(feature = "file-format-reader")]
    let format_label = file_format::FileFormat::from_file(path)
        .ok()
        .map(|fmt| fmt.short_name().unwrap_or_else(|| fmt.name()).to_string());
    #[cfg(not(feature = "file-format-reader"))]
    let format_label: Option<String> = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_uppercase());
    if let Some(label) = format_label {
        parts.push(label);
    }

    let mut got_dims = false;
    #[cfg(any(feature = "image-defaults", feature = "image-all"))]
    if let Ok((w, h)) = image::image_dimensions(path) {
        parts.push(format!("{w}x{h}"));
        got_dims = true;
    }

    if !got_dims && let Some((dims, duration)) = probe_video_metadata(path) {
        if let Some((w, h)) = dims {
            parts.push(format!("{w}x{h}"));
        }
        if let Some(dur) = duration {
            parts.push(format_duration(dur));
        }
    }

    if let Ok(meta) = std::fs::metadata(path) {
        parts.push(crate::display::human_size(meta.len(), true));
        if let Ok(mtime) = meta.modified()
            && let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH)
        {
            parts.push(crate::display::display_epoch(dur.as_secs() as i64));
        }
    }

    let line = if parts.is_empty() {
        path.display().to_string()
    } else {
        format!("{} ({})", path.display(), parts.join(", "))
    };
    line.italic().to_string()
}

/// Probe video dimensions and duration via `ffprobe` when available on `PATH`.
fn probe_video_metadata(path: &Path) -> Option<(Option<(u32, u32)>, Option<u64>)> {
    if !has("ffprobe") {
        return None;
    }
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height:format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let w = lines.next().and_then(|s| s.parse::<u32>().ok());
    let h = lines.next().and_then(|s| s.parse::<u32>().ok());
    let dur = lines
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map(|d| d.round() as u64);
    let dims = w.zip(h);
    (dims.is_some() || dur.is_some()).then_some((dims, dur))
}

fn format_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Print `{path} (<metadata...>)` in italics on a single line for an image/video
/// when `FS_PAGED` is enabled.
pub fn print_image_metadata(path: &Path) {
    println!("{}", format_image_metadata(path));
}

pub fn infer_visual(path: &Path) -> CommandStrategy {
    let words = VISUAL.with(|cell| {
        cell.get_or_init(|| {
            if let Ok(v) = env::var("FS_VISUAL") {
                if !v.is_empty()
                    && let Ok(words) = shell_words::split(&v)
                    && !words.is_empty()
                {
                    return words;
                }
            }

            if let Ok(v) = env::var("VISUAL") {
                if !v.is_empty()
                    && let Ok(words) = shell_words::split(&v)
                    && !words.is_empty()
                {
                    return words;
                }
            }

            Vec::new()
        })
        .clone()
    });

    if words.is_empty() {
        // use our default opener
        return CommandStrategy::SystemOpen;
    }

    let mut cmd: Vec<OsString> = words.into_iter().map(OsString::from).collect();
    cmd.push(path.into());
    CommandStrategy::from(cmd)
}

// ---------------------- EDITOR -----------------------------

/// Editor command line from `FS_EDITOR`, else `EDITOR` (only when its program
/// exists), else the platform default (`notepad` on Windows, `nano` elsewhere).
pub fn editor_cmd() -> Vec<String> {
    let mut base_cmd: Vec<String> = if let Ok(v) = env::var("FS_EDITOR") {
        shell_words::split(&v).unwrap_or_default()
    } else if let Ok(v) = env::var("EDITOR") {
        if let Ok(ret) = shell_words::split(&v)
            && !ret.is_empty()
            && has(&ret[0])
        {
            ret
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    if base_cmd.is_empty() {
        base_cmd = vec![if cfg!(windows) { "notepad" } else { "nano" }.into()]
    }
    base_cmd
}

pub fn infer_editor(path: &Path) -> CommandStrategy {
    // no editor configured: hand the file to the system opener
    if env::var("FS_EDITOR").is_err() && env::var("EDITOR").is_err() {
        return CommandStrategy::SystemOpen;
    }

    let mut cmd: Vec<OsString> = editor_cmd().iter().map(OsString::from).collect();

    // Try to apply line/column if supported
    let editor_name = cmd.first().unwrap().to_str().unwrap();

    let (line, col) = line_column::LINE_COLUMN
        .get()
        .copied()
        .unwrap_or((None, None));

    if let Some(line) = line
        && line >= 0
    {
        match editor_name {
            "micro" => {
                let s = format!("{}:{}", path.display(), line);
                cmd.push(OsString::from(s));
            }
            "vim" | "nvim" => {
                cmd.push(OsString::from(format!("+{}", line)));
                cmd.push(path.into());
            }
            "nano" => {
                if let Some(col) = col
                    && col >= 0
                {
                    cmd.push(OsString::from(format!("+{},{}", line, col)));
                } else {
                    cmd.push(OsString::from(format!("+{}", line)));
                }
                cmd.push(path.into());
            }
            // VS Code / Codium / JetBrains / Sublime / Zed
            "code" | "codium" | "idea" | "subl" | "zed" => {
                if let Some(col) = col
                    && col >= 0
                {
                    cmd.push(OsString::from(format!(
                        "{}:{}:{}",
                        path.display(),
                        line,
                        col
                    )));
                } else {
                    cmd.push(OsString::from(format!("{}:{}", path.display(), line)));
                }
            }

            // Helix
            "hx" => {
                if let Some(col) = col
                    && col >= 0
                {
                    cmd.push(OsString::from(format!(
                        "{}:{}:{}",
                        path.display(),
                        line,
                        col
                    )));
                } else {
                    cmd.push(OsString::from(format!("{}:{}", path.display(), line)));
                }
            }

            // Kakoune
            "kak" => {
                if let Some(col) = col
                    && col >= 0
                {
                    cmd.push(OsString::from(format!("+{}:{}", line, col)));
                } else {
                    cmd.push(OsString::from(format!("+{}", line)));
                }

                cmd.push(path.into());
            }

            // Kate / Geany
            "kate" => {
                cmd.push(OsString::from(format!("-l {}", line)));

                if let Some(col) = col
                    && col >= 0
                {
                    cmd.push(OsString::from(format!("-c {}", col)));
                }

                cmd.push(path.into());
            }

            "geany" => {
                cmd.push(OsString::from(format!("--line {}", line)));

                if let Some(col) = col
                    && col >= 0
                {
                    cmd.push(OsString::from(format!("--column {}", col)));
                }

                cmd.push(path.into());
            }

            // Emacs
            "emacs" => {
                cmd.push(OsString::from(format!("+{}", line)));

                cmd.push(path.into());
            }

            // Notepad++
            "notepad++" | "notepadpp" => {
                let mut arg = format!("-n{}", line);

                if let Some(col) = col
                    && col >= 0
                {
                    arg.push_str(&format!(" -c{}", col));
                }

                cmd.push(OsString::from(arg));

                cmd.push(path.into());
            }
            _ => {
                cmd.push(path.into());
            }
        }
    } else {
        cmd.push(path.into());
    }

    CommandStrategy::from(cmd)
}

// ---------------- EXTRACT -----------------

/// Built-in plain-text extraction for PDF (`pdf_oxide`) and Microsoft Office
/// (`office_oxide`: `.docx`, `.xlsx`, `.pptx`, `.doc`, `.xls`, `.ppt`) files,
/// streamed into the in-process pager.
pub fn extract(path: &Path) -> bool {
    #[cfg(not(feature = "extract"))]
    {
        let _ = path;
        wbog!("Action::Extract requires the 'extract' Cargo feature.");
        false
    }

    #[cfg(feature = "extract")]
    {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());

        match ext.as_deref() {
            Some("pdf") => extract_pdf(path),
            Some("docx" | "xlsx" | "pptx" | "doc" | "xls" | "ppt") => extract_office(path),
            _ => extract_pdf(path) || extract_office(path),
        }
    }
}

#[cfg(feature = "extract")]
fn extract_pdf(path: &Path) -> bool {
    use std::io::{Cursor, Write};

    let Ok(doc) = pdf_oxide::PdfDocument::open(path) else {
        return false;
    };
    let Ok(pages) = doc.page_count() else {
        return false;
    };
    if pages == 0 {
        return false;
    }

    let mut first_idx = None;
    let mut first_text = String::new();
    for idx in 0..pages {
        if let Ok(text) = doc.extract_text(idx)
            && !text.trim().is_empty()
        {
            first_idx = Some(idx);
            first_text = text;
            break;
        }
    }
    let Some(start_idx) = first_idx else {
        return false;
    };

    if start_idx + 1 >= pages {
        if !first_text.ends_with('\n') {
            first_text.push('\n');
        }
        return pager::page_reader(Cursor::new(first_text.into_bytes()), false).is_ok();
    }

    let Ok((reader, mut writer)) = std::io::pipe() else {
        return false;
    };
    std::thread::spawn(move || {
        let write_page = |w: &mut std::io::PipeWriter, page_text: &str, sep: bool| -> bool {
            if sep && w.write_all(b"\n").is_err() {
                return false;
            }
            if w.write_all(page_text.as_bytes()).is_err() {
                return false;
            }
            if !page_text.ends_with('\n') && w.write_all(b"\n").is_err() {
                return false;
            }
            true
        };

        if !write_page(&mut writer, &first_text, false) {
            return;
        }
        for idx in (start_idx + 1)..pages {
            let Ok(text) = doc.extract_text(idx) else {
                continue;
            };
            if text.trim().is_empty() {
                continue;
            }
            if !write_page(&mut writer, &text, true) {
                break;
            }
        }
    });

    pager::page_reader(reader, false).is_ok()
}

#[cfg(feature = "extract")]
fn extract_office(path: &Path) -> bool {
    let Ok(doc) = office_oxide::Document::open(path) else {
        return false;
    };
    let mut text = doc.plain_text();
    if text.trim().is_empty() {
        return false;
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    pager::page_reader(std::io::Cursor::new(text.into_bytes()), false).is_ok()
}
