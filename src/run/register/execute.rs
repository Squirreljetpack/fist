use std::{
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use cba::{
    bait::ResultExt,
    broc::{CommandExt, EnvVars, tty_in_or_inherit, tty_out_or_inherit},
};
use log::info;
#[cfg(unix)]
use log::warn;
use matchmaker::tui::TtyMode;

use crate::{
    abspath::AbsPath,
    aliases::MMState,
    cli::paths::actions_dir,
    clipboard,
    lua::{execute, load_script},
    pager,
    run::state::{
        ConfirmStderr, ExecuteHandlerShouldProcessParent, GLOBAL::db, STACK, STORE, menu_actions,
    },
    utils::{
        command::{command_from_script, forward_stderr},
        formatter::format_state_at,
        prompt::await_continue,
    },
};

/// Execution mode of the `FsAction::Execute*` variants, transported through
/// `state.discriminant_payload`
///
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    /// Marker discriminant for command-output copy ([`crate::run::FsAction::CopyCommand`]
    /// and `CopyCommandAsync`) on the shared `ExecuteSilent`/`ExecuteAsync`
    /// interrupts.
    Copy = 0,
    Normal = 1,
    Paged = 2,
    Inherit = 3,
    Detached = 4,
    Silent = 5,
    /// Generated keybind help ([`crate::run::FsAction::Help`]), handled by the
    /// help interrupt handler along with the document variants below.
    Help = 6,
    MenuAction = 7,
    LuaCommand = 8,
    LuaCommandPaged = 9,
    /// Wait for the child, and prompt for Enter when it exits non-zero before
    /// the TUI is redrawn. Signal termination (no exit code) does not prompt.
    ExecuteOrConfirm = 10,
    /// Wait for the child and always prompt for Enter before the TUI is
    /// redrawn, regardless of the exit status.
    ExecuteWait = 11,
    /// Wait for the menu action's Lua command and prompt for Enter before the TUI is redrawn.
    MenuActionWait = 12,
    /// Run a custom mount or unmount command in the foreground terminal while
    /// the TUI is suspended.
    CustomMount = 13,
    /// Authored help documents, consumed only by the help interrupt handler.
    HelpMenu = 14,
    HelpQueue = 15,
    HelpOptions = 16,
    HelpItemOptions = 18,
}

impl ExecutionMode {
    pub fn discriminant(self) -> u8 {
        self as u8
    }

    /// Resolve `d` to a help mode.
    pub fn from_discriminant_for_help(d: u8) -> Option<Self> {
        match d {
            6 => Some(Self::Help),
            14 => Some(Self::HelpMenu),
            15 => Some(Self::HelpQueue),
            16 => Some(Self::HelpOptions),
            18 => Some(Self::HelpItemOptions),
            _ => None,
        }
    }

    pub fn from_discriminant_for_execute(d: u8) -> Option<Self> {
        match d {
            1 => Some(Self::Normal),
            2 => Some(Self::Paged),
            3 => Some(Self::Inherit),
            7 => Some(Self::MenuAction),
            8 => Some(Self::LuaCommand),
            9 => Some(Self::LuaCommandPaged),
            10 => Some(Self::ExecuteOrConfirm),
            11 => Some(Self::ExecuteWait),
            12 => Some(Self::MenuActionWait),
            _ => None,
        }
    }
    pub fn from_discriminant_for_silent(d: u8) -> Option<Self> {
        match d {
            0 => Some(Self::Copy),
            4 => Some(Self::Detached),
            5 => Some(Self::Silent),
            7 => Some(Self::MenuAction),
            8 => Some(Self::LuaCommand),
            _ => None,
        }
    }
}

/// The lua command for a menu-action payload: discriminant 7/9 payloads are
/// the action key (looked up in the registered menu actions), a discriminant 8
/// payload is the command itself.
pub(super) fn menu_lua_command(
    mode: ExecutionMode,
    payload: &str,
) -> Option<String> {
    match mode {
        ExecutionMode::MenuAction
        | ExecutionMode::MenuActionWait
        | ExecutionMode::LuaCommandPaged => menu_actions().get(payload).map(|a| a.command.clone()),
        ExecutionMode::LuaCommand => Some(payload.to_string()),
        _ => None,
    }
}

/// Run a menu action's lua command with the `(paths, to)` contract: the
/// targeted paths table and an empty destination. The navigation directory
/// is passed as the third argument when present. `set_progress` is not
/// defined here (only queued runs have a progress cell to drive). The command
/// runs in the process cwd — scripts are responsible for `cd`.
pub(super) fn run_menu_lua(
    command: &str,
    paths: &[AbsPath],
    nav_cwd: Option<&AbsPath>,
    allow_input: bool,
) {
    let Some(source) = load_script(command, Some(actions_dir())) else {
        log::error!("Failed to load menu action lua command: {command}");
        return;
    };
    if let Err(e) = execute(&source, paths, "", nav_cwd, None, None, allow_input) {
        log::error!("Menu action lua error: {e}");
    }
}

/// Run a menu action's lua command paged: stdout (from `os.execute`,
/// `io.popen`, prints, …) is piped into the pager while the script runs. The
/// command runs in the process cwd — scripts are responsible for `cd`.
/// `set_progress` is not defined here (only queued runs have a progress cell).
pub(super) fn run_menu_lua_paged(
    command: &str,
    paths: &[AbsPath],
    nav_cwd: Option<&AbsPath>,
) {
    #[cfg(unix)]
    {
        let Some(source) = load_script(command, Some(actions_dir())) else {
            log::error!("Failed to load menu action lua command: {command}");
            return;
        };

        let (reader, writer) = match std::io::pipe() {
            Ok(p) => p,
            Err(e) => {
                warn!("Failed to create stdout pipe for paged lua: {e}; running unpaged");
                run_menu_lua(command, paths, nav_cwd, false);
                return;
            }
        };
        // The pipe write end is dup'd onto fd 1 so the script's stdout lands in
        // the pipe while stderr stays on the terminal for interactive children
        // (e.g. `fx`, which draws its TUI on stderr while stdout is piped); a
        // feeder thread runs the pager on the read end. When minus quits early,
        // `page_reader` drops the read end and later script writes hit EPIPE
        // instead of blocking forever (deadlock guard, D10).
        let redirect = match stdout_redirect::StdoutRedirect::to(&writer) {
            Ok(r) => r,
            Err(e) => {
                warn!("Failed to redirect stdout for paged lua: {e}; running unpaged");
                run_menu_lua(command, paths, nav_cwd, false);
                return;
            }
        };

        let feeder = std::thread::spawn(move || {
            let _ = pager::page_reader(reader, true);
        });

        let result = execute(&source, paths, "", nav_cwd, None, None, false);
        if let Err(e) = result {
            log::error!("Menu action lua error: {e}");
        }

        // Restore stdout, then close the write end: EOF ends the feeder.
        drop(redirect);
        drop(writer);
        let _ = feeder.join();
    }

    #[cfg(not(unix))]
    {
        run_menu_lua(command, paths, nav_cwd, false);
    }
}

#[cfg(unix)]
mod stdout_redirect {
    use std::io;
    use std::os::fd::{AsRawFd, RawFd};

    /// Redirects fd 1 (stdout) to `target` until dropped, then restores it.
    pub struct StdoutRedirect {
        saved: RawFd,
    }

    impl StdoutRedirect {
        pub fn to(target: &impl AsRawFd) -> io::Result<Self> {
            let saved = unsafe { libc::dup(1) };
            if saved < 0 {
                return Err(io::Error::last_os_error());
            }
            if unsafe { libc::dup2(target.as_raw_fd(), 1) } < 0 {
                let e = io::Error::last_os_error();
                unsafe { libc::close(saved) };
                return Err(e);
            }
            Ok(Self { saved })
        }
    }

    impl Drop for StdoutRedirect {
        fn drop(&mut self) {
            unsafe {
                libc::dup2(self.saved, 1);
                libc::close(self.saved);
            }
        }
    }
}

/// Build the command for an execution mode. `Normal`/`ExecuteOrConfirm`/`ExecuteWait`
/// connect stdio to the tty, `Inherit` leaves stdin/stdout/stderr inherited,
/// `Paged` pipes stdout (into the pager), the silent modes use null stdio, and
/// `Detached` additionally applies `.detach()`.
pub(super) fn build_exec_command(
    mode: ExecutionMode,
    cmd: &str,
    cwd: Option<AbsPath>,
    vars: EnvVars,
) -> Option<Command> {
    let interactive = matches!(
        mode,
        ExecutionMode::Normal
            | ExecutionMode::Inherit
            | ExecutionMode::ExecuteOrConfirm
            | ExecutionMode::ExecuteWait
    );
    let mut builder = command_from_script(cmd, interactive);
    builder.envs(vars);
    if let Some(c) = cwd {
        builder.current_dir(c);
    }

    match mode {
        ExecutionMode::Normal | ExecutionMode::ExecuteOrConfirm | ExecutionMode::ExecuteWait => {
            builder
                .stdout(tty_out_or_inherit())
                .stderr(tty_out_or_inherit())
                .stdin(tty_in_or_inherit());
        }
        ExecutionMode::Inherit => {}
        ExecutionMode::Paged => {
            // Pipe stdout to the pager; leave stdin and stderr on the terminal
            // so interactive children (e.g. `fx`, which draws its TUI on stderr
            // while stdout is piped) can run normally and exit without opening
            // the pager when stdout stays empty. Note: kernel mount errors
            // (e.g. macOS NFS "not responding") go straight to `/dev/tty` via
            // `tprintf`, not stderr, so redirecting stderr does not catch them.
            // `FS_PAGED=true` lets lessfilter swap image tokens for metadata
            // and hand `extended` off to `mm pager`.
            builder
                .env("FS_PAGED", "true")
                .stdout(Stdio::piped())
                .stdin(tty_in_or_inherit());
        }
        ExecutionMode::Detached => {
            builder
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .stdin(Stdio::null())
                .detach();
        }
        ExecutionMode::Silent => {
            // silent but not detached
            builder
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .stdin(Stdio::null());
        }
        ExecutionMode::Copy => {
            builder
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
        }
        ExecutionMode::LuaCommand
        | ExecutionMode::MenuAction
        | ExecutionMode::MenuActionWait
        | ExecutionMode::LuaCommandPaged
        | ExecutionMode::Help
        | ExecutionMode::HelpMenu
        | ExecutionMode::HelpQueue
        | ExecutionMode::HelpOptions
        | ExecutionMode::HelpItemOptions
        | ExecutionMode::CustomMount => {
            return None;
        }
    }

    Some(builder)
}

/// Run a command according to its mode: spawn, restore terminal mode before
/// any prompt, wait/page, and bump the selected path on success.
pub(super) fn run_exec(
    mode: ExecutionMode,
    cmd: &str,
    mut builder: Command,
    path: AbsPath,
) {
    if mode == ExecutionMode::Copy {
        if let Some(contents) = builder.read_to_string()._elog()
            && !contents.is_empty()
        {
            clipboard::copy_text(contents, true);
        }
        return;
    }

    // Confirmed presets get their stderr forwarded through the terminal so we
    // can tell whether anything was written; other commands use the terminal
    // directly.
    if STORE::take::<ConfirmStderr>().is_some()
        && matches!(mode, ExecutionMode::Normal | ExecutionMode::Paged)
    {
        builder.stderr(Stdio::piped());
    }

    let preserve_tty_mode = matches!(
        mode,
        ExecutionMode::Normal
            | ExecutionMode::Paged
            | ExecutionMode::Inherit
            | ExecutionMode::ExecuteOrConfirm
            | ExecutionMode::ExecuteWait
    );
    let Some(mut child) = builder._spawn() else {
        return;
    };

    let stderr_written = Arc::new(AtomicBool::new(false));
    if let Some(stderr) = child.stderr.take() {
        forward_stderr(stderr, Arc::clone(&stderr_written));
    }

    let mut prompt = false;
    let ok = match mode {
        ExecutionMode::Paged => match pager::page_child(child) {
            Ok(ok) => {
                info!("Command [{cmd}] paged (success={ok})");
                ok
            }
            Err(e) => {
                info!("Failed to page command [{cmd}]: {e}");
                false
            }
        },
        ExecutionMode::Detached | ExecutionMode::Silent => return,
        ExecutionMode::Normal | ExecutionMode::Inherit => match child.wait() {
            Ok(i) => {
                info!("Command [{cmd}] exited with {i}");
                i.success()
            }
            Err(e) => {
                info!("Failed to wait on command [{cmd}]: {e}");
                false
            }
        },
        ExecutionMode::ExecuteOrConfirm | ExecutionMode::ExecuteWait => match child.wait() {
            Ok(i) => {
                info!("Command [{cmd}] exited with {i}");
                prompt = mode == ExecutionMode::ExecuteWait
                    || (mode == ExecutionMode::ExecuteOrConfirm
                        && i.code().is_some_and(|c| c != 0));
                i.success()
            }
            Err(e) => {
                info!("Failed to wait on command [{cmd}]: {e}");
                prompt = mode == ExecutionMode::ExecuteWait;
                false
            }
        },
        _ => true,
    };

    if preserve_tty_mode {
        TtyMode::restore();
    }
    if prompt || stderr_written.load(Ordering::Relaxed) {
        await_continue();
    }
    if ok {
        db().bump_path(path.is_dir(), path);
    }
}

/// Resolve the execution target: the cwd when the cursor is disabled,
/// otherwise the current item. Honors [`ExecuteHandlerShouldProcessParent`]
/// and returns `None` instead of panicking when there is no target or parent.
/// If `no_take` is true, the [`ExecuteHandlerShouldProcessParent`] flag is not consumed.
pub fn resolve_target(
    state: &MMState<'_>,
    no_take: bool,
) -> Option<AbsPath> {
    if state.picker_ui.results.cursor_disabled() {
        STACK::cwd()
    } else {
        let item = state.current_raw()?;
        let process_parent = if no_take {
            STORE::with::<ExecuteHandlerShouldProcessParent, _>(|_| ()).is_some()
        } else {
            STORE::take::<ExecuteHandlerShouldProcessParent>().is_some()
        };
        if process_parent {
            item.path.parent().map(AbsPath::new_unchecked)
        } else {
            Some(item.path.clone())
        }
    }
}

/// Collect the filesystem environment for execution commands: the formatted
/// preview command plus rg highlight/scroll positions when in an rg view.
/// Capture before spawning any task.
pub(super) fn collect_exec_env(
    state: &MMState<'_>,
    path: &AbsPath,
) -> EnvVars {
    let mut vars = state.make_env_vars();

    if STACK::in_rg() {
        if let Some(item) = state.current_raw()
            && let Some((line, col)) = item.loc()
        {
            vars.push(("HIGHLIGHT_LINE".to_string(), line.to_string()));
            if col != 0 {
                vars.push(("HIGHLIGHT_COLUMN".to_string(), col.to_string()));
            }
        };
        if let Some(p) = state.preview_ui.as_ref() {
            vars.push(("SCROLL_LINE".to_string(), p.text_offset().to_string()));
        }
    }
    let preview_cmd = format_state_at(state.preview_payload(), state, path);
    vars.push(("FS_PREVIEW_COMMAND".to_string(), preview_cmd));

    vars
}
