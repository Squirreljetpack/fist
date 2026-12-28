//! random utilities

use std::env;
use std::ffi::OsString;
use std::io::IsTerminal;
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
use crate::abspath::AbsPath;
use crate::cli::paths::current_exe;
use crate::lessfilter::action::CommandStrategy;
use crate::lessfilter::mime_helpers::is_text_file;
use crate::pager;

pub fn show_header(path: &Path) {
    // the tty gate is disabled: the header prints on every stdout
    // if !std::io::stdout().is_terminal() {
    let path = AbsPath::new(path);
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

            let join = is_text_file(path).then_some(std::thread::spawn(move || count_file(_path)));

            let ret = cmd
                .arg("-bL")
                .arg("--")
                .arg(path)
                // .stderr(Stdio::null())
                .output()
                ._ebog();

            if let Some(s) = &ret {
                let s = String::from_utf8_lossy(&s.stdout);
                if !std::io::stdout().is_terminal() && !first {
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

/// Whether a GUI desktop session is available for launching the system opener.
///
/// - Unix (non-macOS): requires `DISPLAY` or `WAYLAND_DISPLAY`.
/// - macOS / Windows: assumes a desktop session unless running over SSH.
pub fn has_desktop_session() -> bool {
    let has_env = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        !has_env("SSH_TTY") && !has_env("SSH_CONNECTION")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        has_env("DISPLAY") || has_env("WAYLAND_DISPLAY")
    }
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

fn parse_editor_var(val: &str) -> Option<Vec<String>> {
    let (prog, args) = cba::broc::parse_cmdline(val)?;
    let mut words = Vec::with_capacity(1 + args.len());
    words.push(prog.to_string_lossy().into_owned());
    words.extend(args.into_iter().map(|a| a.to_string_lossy().into_owned()));
    Some(words)
}

/// Configured editor command line from `FS_EDITOR`, else `EDITOR` (only when
/// its program exists). Returns `None` when neither is set to a usable command.
fn configured_editor_cmd() -> Option<Vec<String>> {
    if let Ok(v) = env::var("FS_EDITOR")
        && let Some(words) = parse_editor_var(&v)
    {
        return Some(words);
    }
    if let Ok(v) = env::var("EDITOR")
        && let Some(words) = parse_editor_var(&v)
        && has(&words[0])
    {
        return Some(words);
    }
    None
}

/// Editor command line from `FS_EDITOR`, else `EDITOR` (only when its program
/// exists), else the platform default (`notepad` on Windows, `nano` elsewhere).
pub fn editor_cmd() -> Vec<String> {
    configured_editor_cmd()
        .unwrap_or_else(|| vec![if cfg!(windows) { "notepad" } else { "nano" }.into()])
}

pub fn infer_editor(path: &Path) -> CommandStrategy {
    // On Unix, no editor configured hands the file to the system opener; on
    // Windows, fall through to `editor_cmd()` (`notepad`), which blocks until
    // closed instead of returning immediately via `cmd /C start`.
    #[cfg(not(windows))]
    if configured_editor_cmd().is_none() {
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

#[cfg(feature = "extract")]
#[derive(Copy, Clone, PartialEq, Eq)]
enum ExtractDocKind {
    Pdf,
    Office,
}

#[cfg(feature = "extract")]
fn detect_extract_kind(path: &Path) -> Option<ExtractDocKind> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf") => return Some(ExtractDocKind::Pdf),
        Some("docx" | "xlsx" | "pptx" | "doc" | "xls" | "ppt") => {
            return Some(ExtractDocKind::Office);
        }
        _ => {}
    }

    #[cfg(feature = "file-format-reader")]
    if let Ok(fmt) = file_format::FileFormat::from_file(path) {
        return match fmt.media_type() {
            "application/pdf" => Some(ExtractDocKind::Pdf),
            "application/msword"
            | "application/vnd.ms-excel"
            | "application/vnd.ms-powerpoint"
            | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            | "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
                Some(ExtractDocKind::Office)
            }
            _ => None,
        };
    }

    None
}

/// Built-in extraction for PDF (`pdf_oxide`) and Microsoft Office
/// (`office_oxide`: `.docx`, `.xlsx`, `.pptx`, `.doc`, `.xls`, `.ppt`) files.
///
/// Renders Markdown through `PG_MARKDOWN=true mm pager` when `mode` is
/// [`ExtractMode::Markdown`](super::config::ExtractMode::Markdown) and `mm` is
/// installed, falling back to paragraph-reflowed plain text otherwise.
pub fn extract(
    path: &Path,
    mode: super::config::ExtractMode,
    interactive: bool,
    print_header: bool,
    print_metadata: bool,
) -> bool {
    #[cfg(not(feature = "extract"))]
    {
        let _ = (path, mode, interactive, print_header, print_metadata);
        wbog!("Action::Extract requires the 'extract' Cargo feature.");
        false
    }

    #[cfg(feature = "extract")]
    {
        let Some(kind) = detect_extract_kind(path) else {
            return false;
        };
        let use_markdown = mode == super::config::ExtractMode::Markdown && has("mm");

        let ok = if use_markdown {
            let md = match kind {
                ExtractDocKind::Pdf => extract_pdf_markdown(path),
                ExtractDocKind::Office => extract_office_markdown(path),
            };
            md.is_some_and(|md| {
                if print_header {
                    show_header(path);
                }
                pipe_markdown_to_mm(&md, interactive)
            })
        } else {
            match kind {
                ExtractDocKind::Pdf => extract_pdf_plain(path, interactive, print_header),
                ExtractDocKind::Office => extract_office_plain(path, interactive, print_header),
            }
        };

        if ok && print_metadata {
            show_simple_metadata(path, false);
        }
        ok
    }
}

#[cfg(feature = "extract")]
type PageRenderer =
    fn(&pdf_oxide::PdfDocument, usize, &pdf_oxide::converters::ConversionOptions) -> Option<String>;

/// The first page of `doc` that renders to non-empty text, with its index.
#[cfg(feature = "extract")]
fn first_rendered_page(
    doc: &pdf_oxide::PdfDocument,
    pages: usize,
    opts: &pdf_oxide::converters::ConversionOptions,
    render: PageRenderer,
) -> Option<(usize, String)> {
    (0..pages).find_map(|idx| render(doc, idx, opts).map(|text| (idx, text)))
}

/// Hand `first` and every later non-empty page of `doc` to `sink`, joined by
/// `sep`. `sink` returning false means the reader is gone and ends the walk.
#[cfg(feature = "extract")]
fn stream_pages(
    doc: &pdf_oxide::PdfDocument,
    pages: usize,
    opts: &pdf_oxide::converters::ConversionOptions,
    sep: &str,
    render: PageRenderer,
    (start, first): (usize, String),
    mut sink: impl FnMut(&str) -> bool,
) {
    if !sink(&first) {
        return;
    }
    for idx in (start + 1)..pages {
        let Some(text) = render(doc, idx, opts) else {
            continue;
        };
        if !sink(sep) || !sink(&text) {
            return;
        }
    }
}

#[cfg(feature = "extract")]
fn pdf_conversion_options() -> pdf_oxide::converters::ConversionOptions {
    pdf_oxide::converters::ConversionOptions {
        detect_headings: true,
        extract_tables: true,
        include_images: false,
        expand_ligatures: true,
        include_artifacts: false,
        ..Default::default()
    }
}

#[cfg(feature = "extract")]
fn extract_pdf_markdown(path: &Path) -> Option<String> {
    let doc = pdf_oxide::PdfDocument::open(path).ok()?;
    let pages = doc.page_count().ok()?;
    let opts = pdf_conversion_options();
    let first = first_rendered_page(&doc, pages, &opts, pdf_page_markdown)?;

    let mut out = String::new();
    stream_pages(
        &doc,
        pages,
        &opts,
        "\n\n---\n\n",
        pdf_page_markdown,
        first,
        |part| {
            out.push_str(part);
            true
        },
    );
    out.push('\n');
    Some(out)
}

#[cfg(feature = "extract")]
fn pdf_page_markdown(
    doc: &pdf_oxide::PdfDocument,
    idx: usize,
    opts: &pdf_oxide::converters::ConversionOptions,
) -> Option<String> {
    let md = doc.to_markdown(idx, opts).ok()?;
    let trimmed = md.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(feature = "extract")]
fn extract_office_markdown(path: &Path) -> Option<String> {
    let doc = office_oxide::Document::open(path).ok()?;
    let mut md = doc.to_markdown();
    if md.trim().is_empty() {
        return None;
    }
    if !md.ends_with('\n') {
        md.push('\n');
    }
    Some(md)
}

#[cfg(feature = "extract")]
fn pipe_markdown_to_mm(
    markdown: &str,
    interactive: bool,
) -> bool {
    let mut cmd = Command::new("mm");
    cmd.arg("pager")
        .env("PG_MARKDOWN", "true")
        .stdin(Stdio::piped());
    if interactive {
        cmd.env("PG_INTERACTIVE", "true");
    }
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = std::io::Write::write_all(&mut stdin, markdown.as_bytes());
    }
    child.wait().is_ok_and(|s| s.success())
}

#[cfg(feature = "extract")]
fn pdf_page_plain(
    doc: &pdf_oxide::PdfDocument,
    idx: usize,
    opts: &pdf_oxide::converters::ConversionOptions,
) -> Option<String> {
    let raw = doc.to_plain_text(idx, opts).ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let cleaned = pdf_oxide::converters::TextPostProcessor::rejoin_hyphenated_words(&raw);
    (!cleaned.trim().is_empty()).then_some(cleaned)
}

#[cfg(feature = "extract")]
fn page_plain_reader<R: std::io::Read>(
    mut reader: R,
    interactive: bool,
) -> bool {
    if interactive && has("mm") {
        let Ok(mut child) = Command::new("mm")
            .arg("pager")
            .env("PG_INTERACTIVE", "true")
            .env("PG_RAW", "true")
            .stdin(Stdio::piped())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = std::io::copy(&mut reader, &mut stdin);
        }
        return child.wait().is_ok_and(|s| s.success());
    }
    pager::page_reader(reader, false).is_ok()
}

#[cfg(feature = "extract")]
fn extract_pdf_plain(
    path: &Path,
    interactive: bool,
    print_header: bool,
) -> bool {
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

    let opts = pdf_conversion_options();
    let Some((start, mut first)) = first_rendered_page(&doc, pages, &opts, pdf_page_plain) else {
        return false;
    };

    if print_header {
        show_header(path);
    }

    if start + 1 >= pages {
        if !first.ends_with('\n') {
            first.push('\n');
        }
        return page_plain_reader(Cursor::new(first.into_bytes()), interactive);
    }

    let Ok((reader, mut writer)) = std::io::pipe() else {
        return false;
    };
    std::thread::spawn(move || {
        let mut write = |text: &str| -> bool {
            writer.write_all(text.as_bytes()).is_ok()
                && (text.ends_with('\n') || writer.write_all(b"\n").is_ok())
        };
        stream_pages(
            &doc,
            pages,
            &opts,
            "\n\n",
            pdf_page_plain,
            (start, first),
            &mut write,
        );
    });

    page_plain_reader(reader, interactive)
}

#[cfg(feature = "extract")]
fn extract_office_plain(
    path: &Path,
    interactive: bool,
    print_header: bool,
) -> bool {
    let Ok(doc) = office_oxide::Document::open(path) else {
        return false;
    };
    let mut text = doc.plain_text();
    if text.trim().is_empty() {
        return false;
    }
    if print_header {
        show_header(path);
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    page_plain_reader(std::io::Cursor::new(text.into_bytes()), interactive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_editor_var_preserves_windows_paths() {
        #[cfg(windows)]
        {
            assert_eq!(
                parse_editor_var(r#""C:\Program Files\Neovim\bin\nvim.exe" -u NONE"#),
                Some(vec![
                    r"C:\Program Files\Neovim\bin\nvim.exe".to_string(),
                    "-u".to_string(),
                    "NONE".to_string(),
                ])
            );
        }
        assert_eq!(parse_editor_var("   "), None);
        assert_eq!(parse_editor_var(""), None);
    }

    #[cfg(windows)]
    #[test]
    fn infer_editor_falls_back_to_notepad_when_unset() {
        if env::var_os("FS_EDITOR").is_none() && env::var_os("EDITOR").is_none() {
            let path = Path::new("sample.txt");
            assert_eq!(
                infer_editor(path),
                CommandStrategy::Prog(OsString::from("notepad"), vec![OsString::from(path)])
            );
        }
    }
}
