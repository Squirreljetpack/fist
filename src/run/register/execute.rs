use std::process::{Command, Stdio};

use cba::broc::{CommandExt, EnvVars, tty_or_inherit};
use log::info;
#[cfg(unix)]
use log::warn;

use crate::{
    abspath::AbsPath,
    aliases::MMState,
    cli::paths::actions_dir,
    lua::{execute, load_script},
    pager,
    run::state::{ExecuteHandlerShouldProcessParent, STACK, STORE, menu_actions},
    utils::{
        command::{command_from_script, command_log_stderr, command_stderr_file},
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
/// `io.popen`, prints, …) is piped into the pager while the script runs, and
/// stderr is routed to the command log so child output cannot reach the TUI
/// screen. The command runs in the process cwd — scripts are responsible for
/// `cd`. `set_progress` is not defined here (only queued runs have a progress
/// cell).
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
        // the pipe; a feeder thread runs the pager on the read end. When minus
        // quits early, `page_reader` drops the read end and later script writes
        // hit EPIPE instead of blocking forever (deadlock guard, D10).
        let redirect = match fd_redirect::FdRedirect::redirect(1, &writer) {
            Ok(r) => r,
            Err(e) => {
                warn!("Failed to redirect stdout for paged lua: {e}; running unpaged");
                run_menu_lua(command, paths, nav_cwd, false);
                return;
            }
        };
        // stderr is dup'd onto the command log (or `/dev/null` when
        // unconfigured or the log cannot be opened) for the run's duration so
        // `os.execute`/`io.popen` children cannot print onto the TUI screen;
        // under `-v`/`-q` (inherited stderr) `command_stderr_file()` returns
        // `None` and fd 2 stays on the terminal.
        let stderr_log = command_stderr_file();
        let stderr_redirect =
            stderr_log
                .as_ref()
                .and_then(|log| match fd_redirect::FdRedirect::redirect(2, log) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        warn!("Failed to redirect stderr for paged lua: {e}");
                        None
                    }
                });

        let feeder = std::thread::spawn(move || {
            let _ = pager::page_reader(reader, true);
        });

        let result = execute(&source, paths, "", nav_cwd, None, None, false);
        if let Err(e) = result {
            log::error!("Menu action lua error: {e}");
        }

        // Restore stdout and stderr, then close the write end: EOF ends the
        // feeder.
        drop(stderr_redirect);
        drop(stderr_log);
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
mod fd_redirect {
    use std::io;
    use std::os::fd::{AsRawFd, RawFd};

    /// Redirects `fd` to `target` until dropped, then restores the original.
    pub struct FdRedirect {
        fd: RawFd,
        saved: RawFd,
    }

    impl FdRedirect {
        pub fn redirect(
            fd: RawFd,
            target: &impl AsRawFd,
        ) -> io::Result<Self> {
            let saved = unsafe { libc::dup(fd) };
            if saved < 0 {
                return Err(io::Error::last_os_error());
            }
            if unsafe { libc::dup2(target.as_raw_fd(), fd) } < 0 {
                let e = io::Error::last_os_error();
                unsafe { libc::close(saved) };
                return Err(e);
            }
            Ok(Self { fd, saved })
        }
    }

    impl Drop for FdRedirect {
        fn drop(&mut self) {
            unsafe {
                libc::dup2(self.saved, self.fd);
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
    let mut builder = command_from_script(cmd);
    builder.envs(vars);
    if let Some(c) = cwd {
        builder.current_dir(c);
    }

    match mode {
        ExecutionMode::Normal | ExecutionMode::ExecuteOrConfirm | ExecutionMode::ExecuteWait => {
            builder
                .stdout(tty_or_inherit())
                .stderr(tty_or_inherit())
                .stdin(tty_or_inherit());
        }
        ExecutionMode::Inherit => {}
        ExecutionMode::Paged => {
            // prepare to pipe stdout to the pager; stdin stays on the terminal
            // so interactive children can still read keys. `FS_PAGED=true` lets
            // lessfilter swap image tokens for metadata and hand `extended` off
            // to `mm pager`. stderr goes to the command log (or the terminal
            // under `-v`/`-q`): a child touching a dead mount would otherwise
            // print kernel errors straight onto the TUI screen.
            builder
                .env("FS_PAGED", "true")
                .stdout(Stdio::piped())
                .stdin(tty_or_inherit())
                .stderr(command_log_stderr().unwrap_or_else(Stdio::null));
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

/// Wait for a spawned child according to its mode and report whether the
/// execution counts as successful (used for the db bump). The silent modes do
/// not wait: a successful spawn counts, child completion is unknown.
pub(super) fn wait_exec(
    mode: ExecutionMode,
    cmd: &str,
    mut child: std::process::Child,
) -> bool {
    match mode {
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
        ExecutionMode::Detached | ExecutionMode::Silent => false,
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
                if mode == ExecutionMode::ExecuteWait
                    || (mode == ExecutionMode::ExecuteOrConfirm && i.code().is_some_and(|c| c != 0))
                {
                    await_continue();
                }
                i.success()
            }
            Err(e) => {
                info!("Failed to wait on command [{cmd}]: {e}");
                if mode == ExecutionMode::ExecuteWait {
                    await_continue();
                }
                false
            }
        },
        _ => true,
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
