//! Lean pager: uncolored minus for command output and plain-text fallback.
//!
//! [`page_child`] pages a spawned command's stdout, [`page_reader`] any
//! stream, and [`page_file`] a file. `force_tty` (execute paths) draws on
//! `/dev/tty`; otherwise stdout is probed — a terminal runs interactive minus
//! on it, a pipe or file is streamed straight through without paging. The
//! pager never starts on empty output.

use std::io::IsTerminal;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Cursor, Read, Write},
    path::Path,
    process::Child,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use crate::config::pager_cfg;
use cba::broc::ChildExt;
#[cfg(unix)]
use cba::broc::TTY_HANDLE;
use log::error;
use minus::{LineNumbers, Pager, hooks::Hook, input::InputEvent};

/// Prompt shown when `prompt` is unset.
const DEFAULT_PROMPT: &str = "alt-h for help, q to quit";

/// Hint shown while text is selected, when copying needs `y`.
const SELECTION_HINT: &str = "y to copy, Esc to clear";

/// Apply the pager config: line numbers, follow mode, line wrap, smart-case
/// search, the footer prompt, and the copy binding.
fn configure_pager(pager: &Pager) {
    let cfg = pager_cfg();

    let _ = pager.set_line_numbers(if cfg.line_numbers {
        LineNumbers::Enabled
    } else {
        LineNumbers::Disabled
    });
    if cfg.follow {
        let _ = pager.follow_output(true);
    }
    if !cfg.wrap {
        let _ = pager.horizontal_scroll(true);
    }
    let _ = pager.set_prompt(cfg.prompt.clone().unwrap_or_else(|| DEFAULT_PROMPT.into()));
    let _ = pager.set_smart_case(cfg.smart_case);

    // Default bindings plus Alt-h help, Alt-w wrap toggle, horizontal mouse
    // scroll, and copy-to-clipboard.
    let mut input_register = minus::input::HashedEventRegister::default();
    input_register.add_help_key(&[]);
    input_register.add_described_key_events(&["m-w"], "toggle line wrap", |_, ps| {
        InputEvent::HorizontalScroll(!ps.screen.line_wrapping())
    });
    if cfg.mouse_horizontal_scroll {
        input_register.add_horizontal_mouse_scroll();
    }
    let toast_pager = pager.clone();
    if cfg.copy_on_select {
        input_register.add_mouse_events(&["left:up"], move |_, ps| {
            if ps.selection.is_some()
                && ps.selection != ps.selection_anchor
                && let Some(text) = ps.extract_selection()
            {
                crate::clipboard::copy_from_pager(text);
                let _ = toast_pager.send_toast("Copied!");
            }
            InputEvent::ClearSelection
        });
    } else {
        input_register.add_copy_key(&["y"], move |text| {
            crate::clipboard::copy_from_pager(text.to_string());
            let _ = toast_pager.send_toast("Copied!");
        });
        let _ = pager.set_selection_hint(SELECTION_HINT);
    }
    let _ = pager.set_input_classifier(Box::new(input_register));
}

/// Neutralize minus's pre-populated `PostPagerExit` id-1 hook (`process::exit`)
/// and, when paging a child process, install id-2 to kill it when the pager is
/// quit early. The hook only kills; [`page_child`] reaps the child afterwards,
/// which a take-and-reap in the hook would prevent.
fn configure_hooks(
    pager: &Pager,
    child: Option<&Arc<Mutex<Option<Child>>>>,
) {
    let _ = pager.remove_hook(Hook::PostPagerExit, 1);
    let _ = pager.add_hook(Hook::PostPagerExit, 1, Box::new(|_| {}));
    if let Some(child) = child {
        let child_hook = Arc::clone(child);
        let _ = pager.add_hook(
            Hook::PostPagerExit,
            2,
            Box::new(move |_| kill_child(&child_hook)),
        );
    }
}

/// Kill a still-running child without reaping it, leaving the [`Child`] in
/// place so the caller can wait on it and read its exit status.
fn kill_child(slot: &Mutex<Option<Child>>) {
    if let Some(child) = slot.lock().unwrap().as_mut() {
        let _ = child.kill();
    }
}

/// Grace period before killing a paged child that kept running after stdout closed.
const CHILD_WAIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Page a spawned child's stdout, or wait for a child that has none. Returns
/// once the child has been reaped; quitting the pager early kills it through
/// the `PostPagerExit` hook, and a child that lingers past stdout EOF is
/// killed after [`CHILD_WAIT_TIMEOUT`].
pub fn page_child(mut child: Child) -> io::Result<bool> {
    let Some(stdout) = child.stdout.take() else {
        return Ok(child.wait()?.success());
    };
    let slot = Arc::new(Mutex::new(Some(child)));
    let paged = page_into(stdout, true, Some(Arc::clone(&slot)));
    // The hook killed the child when the pager exited early; otherwise wait
    // briefly for it to exit as its stdout pipe closed, then kill and reap it.
    let mut child = slot
        .lock()
        .unwrap()
        .take()
        .expect("child remains in slot until reaped");
    let status_ok = match child.wait_with_timeout(CHILD_WAIT_TIMEOUT) {
        Ok(status) => status.success(),
        Err(e) if e.kind() == io::ErrorKind::TimedOut => false,
        Err(e) => return Err(e),
    };
    paged.map(|shown| shown && status_ok)
}

/// Page any reader. `force_tty` draws on `/dev/tty` (the caller owns stdout);
/// with `force_tty = false` a non-terminal stdout is streamed through unpaged.
pub fn page_reader<R: Read>(
    r: R,
    force_tty: bool,
) -> io::Result<()> {
    page_into(r, force_tty, None).map(|_| ())
}

/// Page a file to the current process's stdout — the lessfilter fallback when
/// `mm` is not on `PATH`.
pub fn page_file(path: &Path) -> io::Result<()> {
    let file =
        File::open(path).inspect_err(|e| error!("pager: cannot open {}: {e}", path.display()))?;
    page_reader(file, false)
}

/// Shared implementation of [`page_child`] and [`page_reader`]. Returns `false`
/// when `force_tty` could not attach to `/dev/tty`.
fn page_into<R: Read>(
    source: R,
    force_tty: bool,
    child: Option<Arc<Mutex<Option<Child>>>>,
) -> io::Result<bool> {
    // Never start a pager on empty output: probe the first line and hand it
    // back to the feed.
    let mut feed = BufReader::new(source);
    let mut first_line = Vec::new();
    if feed.read_until(b'\n', &mut first_line)? == 0 {
        return Ok(true);
    }
    let mut feed = Cursor::new(first_line).chain(feed);

    if force_tty || std::io::stdout().is_terminal() {
        page_tty(feed, force_tty, child)
    } else {
        // stdout is not a terminal: no paging — stream straight through.
        let mut stdout = io::stdout().lock();
        io::copy(&mut feed, &mut stdout)?;
        stdout.flush()?;
        Ok(true)
    }
}

/// Open a writable handle to the controlling terminal (`/dev/tty` on Unix,
/// `CONOUT$` on Windows).
fn open_tty_output() -> Option<File> {
    #[cfg(unix)]
    {
        TTY_HANDLE.as_ref().and_then(|tty| tty.try_clone().ok())
    }
    #[cfg(windows)]
    {
        // `CONOUT$` is the active console screen buffer. `read(true)` grants
        // `GENERIC_READ`, which `GetConsoleMode` (`crossterm::tty::IsTty`)
        // requires in order to recognize the handle as a terminal.
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("CONOUT$")
            .ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// Interactive minus. With `force_tty` the output sink is the controlling
/// terminal (`/dev/tty` on Unix, `CONOUT$` on Windows); otherwise minus keeps
/// its default stdout sink, which the caller verified is a terminal. Streams
/// feed incrementally. Returns `false` when `force_tty` could not attach to a
/// controlling terminal.
fn page_tty(
    mut source: impl Read,
    force_tty: bool,
    child: Option<Arc<Mutex<Option<Child>>>>,
) -> io::Result<bool> {
    let pager = Pager::new();
    configure_pager(&pager);
    if force_tty {
        if let Some(tty) = open_tty_output() {
            if let Err(e) = pager.set_output_sink(tty) {
                error!("pager: failed setting minus output sink: {e}");
                io::copy(&mut source, &mut io::sink())?;
                return Ok(false);
            }
        } else if cfg!(windows) && io::stderr().is_terminal() {
            if let Err(e) = pager.set_output_sink(io::stderr()) {
                error!("pager: failed setting minus output sink: {e}");
                io::copy(&mut source, &mut io::sink())?;
                return Ok(false);
            }
        } else if cfg!(windows) && io::stdout().is_terminal() {
            // keep minus's default stdout sink
        } else {
            // No controlling terminal: don't run minus; drop the output.
            error!("pager: controlling terminal is unavailable; dropping output");
            io::copy(&mut source, &mut io::sink())?;
            return Ok(false);
        }
    }
    configure_hooks(&pager, child.as_ref());

    let pager_for_thread = pager.clone();
    let pager_thread = thread::spawn(move || {
        if let Err(e) = minus::dynamic_paging(pager_for_thread) {
            error!("pager: minus failed: {e}");
        }
    });

    let mut feed = BufReader::new(source);
    let mut line = Vec::new();
    loop {
        line.clear();
        match feed.read_until(b'\n', &mut line) {
            Ok(0) => break, // EOF: the command finished (or was killed)
            Ok(_) => {
                let text = String::from_utf8_lossy(&line).into_owned();
                if pager.push_str(text).is_err() {
                    break; // pager quit; stop feeding
                }
            }
            Err(e) => {
                error!("pager: failed reading output: {e}");
                break;
            }
        }
    }
    drop(feed);
    let _ = pager.end_data();
    if pager_thread.join().is_err() {
        error!("pager: minus thread panicked");
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use minus::OutputSink;

    #[test]
    fn open_tty_output_reports_tty_when_available() {
        if let Some(tty) = open_tty_output() {
            assert!(
                OutputSink::is_tty(&tty),
                "open_tty_output handle must be recognized as a terminal by minus"
            );
        }
    }
}
