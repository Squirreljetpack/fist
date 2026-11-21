//! random utilities

use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};
use std::{cell::OnceCell, fs::File};

use cba::bait::ResultExt;
use cba::bo::map_reader_lines;
use cba::bring::TableBuilder;
use cba::broc::CommandExt;
use cba::{StringError, wbog};
use cba::{bo::MapReaderError, bog::BogOkExt, broc::has};
use crossterm::style::Stylize;

pub use super::application_helper::{application_has_icon, application_icon_path};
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

    #[cfg(any(feature = "image-defaults", feature = "image-all"))]
    if let Ok((w, h)) = image::image_dimensions(path) {
        parts.push(format!("{w}x{h}"));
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

/// Print `{path} (<metadata...>)` in italics on a single line for an image
/// when `FS_PAGED` is enabled.
pub fn print_image_metadata(path: &Path) {
    println!("{}", format_image_metadata(path));
}

/// Image preview for a file: single-line italicized metadata when `paged`
/// (`FS_PAGED=true`) is active, a native `<MM_IMAGE>` header when stdout is
/// captured, and `mm image` when stdout is a terminal. `max_w` bounds the
/// rendered width in columns.
pub fn image_viewer(
    path: &Path,
    max_w: Option<u8>,
    paged: bool,
) -> CommandStrategy {
    if paged {
        return CommandStrategy::ImageMetadata(path.to_path_buf());
    }
    if !atty::is(atty::Stream::Stdout) {
        #[cfg(any(feature = "image-defaults", feature = "image-all"))]
        {
            // A bounded width fills that many columns, the height following the
            // aspect ratio (and scrolling when it overflows the pane).
            let options = max_w.map(|max_w| format!("hfit=fill:{max_w} vfit=crop"));
            return CommandStrategy::Image(path.to_path_buf(), options);
        }
    }

    // `mm image` emits the `<MM_IMAGE>` header itself when stdout is captured
    // and renders in the terminal otherwise; a missing `mm` fails at spawn.
    let mut cmd: Vec<OsString> = vec!["mm".into(), "image".into(), "--".into(), path.into()];
    if let Some(w) = max_w {
        cmd.push(format!("hfit=fill:{w}").into());
        cmd.push("vfit=crop".into());
    }
    CommandStrategy::from(cmd)
}
/// Attach `header_lines` to an image request so the text lines emitted before it
/// stay above the image when it is panned.
pub fn with_header_lines(
    strategy: CommandStrategy,
    header_lines: u8,
) -> CommandStrategy {
    match strategy {
        CommandStrategy::Image(path, options) => {
            let options = match options {
                Some(options) => format!("{options} header_lines={header_lines}"),
                None => format!("header_lines={header_lines}"),
            };
            CommandStrategy::Image(path, Some(options))
        }
        other => other,
    }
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

// todo: maybe we inhouse this with some kind of extractor library
// although kreuzberg seems a bit overweight if using as a lib
pub fn extract(path: &Path) -> bool {
    if !has("kreuzberg") {
        wbog!("Action::Extract requires the 'kreuzberg' command.");
        return false;
    }

    let Some((_child, kreuzberg)) = Command::new("kreuzberg")
        .args(["extract", "--output-format=plain"])
        .arg(path)
        .stdout(Stdio::piped())
        .spawn_piped()
        ._elog()
    else {
        return false;
    };

    // pipe kreuzberg's plain text straight into the in-process pager
    pager::page_reader(kreuzberg, false).is_ok()
}
