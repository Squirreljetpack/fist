mod execute;
mod handlers;
pub mod help;
use execute::*;
pub use execute::{ExecutionMode, resolve_target};
pub use handlers::{paste_handler, query_handler, sync_handler};
pub use help::{OverlayHelp, request_menu_help, request_overlay_help};

use std::{
    ffi::OsString,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use cba::{
    bait::ResultExt,
    broc::{CommandExt, SHELL},
};
use easy_ext::ext;
use log::{info, warn};
use matchmaker::{message::Interrupt, preview::AppendOnly};
use tokio::io::AsyncReadExt;

use crate::run::state::GLOBAL::db;
use crate::{
    clipboard,
    run::{
        FsMatchmaker,
        item::PathItem,
        reload::fs_reload,
        state::{ConfirmStderr, MenuCommandPaths, STACK, STORE, TASKS},
        view::FsView,
    },
    utils::{
        command::{forward_stderr, tokio_from_script},
        formatter::{format_item, format_state, format_state_at},
        prompt::await_continue,
    },
};

#[ext(MMExt)]
// overrides to support static formatter
impl FsMatchmaker {
    pub fn register_help_handler(
        &mut self,
        help_factory: matchmaker::HelpFactory,
        help_config: matchmaker::config::HelpDisplayConfig,
        binds: std::sync::Arc<
            arc_swap::ArcSwap<matchmaker::binds::ResolvedBindMap<crate::run::FsAction>>,
        >,
    ) {
        help::register_help_handler(self, help_factory, help_config, binds);
    }

    pub fn register_reload_handler(&mut self) {
        self.register_interrupt_handler(Interrupt::Reload, move |state| {
            if state.payload().is_empty() {
                // The builtin `Reload` action (mm's `Reload`, e.g. alt-r):
                // re-read the current view's source in place. Save the cursor
                // first, like the watcher's reload (`SaveInput` + `Reload`).
                let (content, index) = (
                    state.picker_ui.query.input(),
                    state.picker_ui.results.index(),
                );
                STACK::save_input(content, index);
                fs_reload(state, false, false);
                return;
            }

            let template = state.payload();
            // User reload event: create a custom view
            if state.current_raw().is_some() {
                let script = format_state(template, state);
                log::debug!("Reloading: {script}");
                let (shell, arg) = &*SHELL;
                let command = (
                    OsString::from(shell),
                    vec![OsString::from(arg), script.into()],
                );
                let view = FsView::new_custom(
                    STACK::_cwd(),
                    STACK::visibility(),
                    Some(command),
                    false,
                    fist_types::filters::SortOrder::none,
                    None,
                    None,
                    None,
                );

                if STACK::with_current(|p| *p != view) {
                    STACK::push(view);
                    fs_reload(state, true, false)
                } else {
                    STACK::with_current_mut(|p| *p = view);
                    fs_reload(state, false, false)
                }
            }
        });
    }

    /// Handles `Interrupt::Execute`: the fist execution modes (`Execute`,
    /// `ExecPaged`, `ExecInherit`) and bare templates from e.g. `FsAction::Advance`
    /// (no discriminant = [`ExecutionMode::Normal`]). Waits for the child.
    pub fn register_execute_handler(&mut self) {
        self.register_interrupt_handler(Interrupt::Execute, move |state| {
            if state.discriminant_payload == Some(ExecutionMode::CustomMount.discriminant()) {
                state.discriminant_payload.take();
                state.clear_interrupt();
                crate::run::mounts::run_custom_fg();
                return;
            }
            if state.payload().is_empty() {
                return;
            }
            let mode = match state
                .discriminant_payload
                .take()
                .and_then(ExecutionMode::from_discriminant_for_execute)
            {
                Some(x) => x,
                _ => ExecutionMode::Normal,
            };
            // menu action execution (discriminants 7/8/9): the payload is not a
            // command template — it is the action key (7/9) or the command
            // itself (8). The targeted paths were stashed at menu activation.
            if let Some(lua_cmd) = menu_lua_command(mode, state.payload()) {
                let Some(paths) = STORE::take::<MenuCommandPaths>() else {
                    warn!("Menu action executed without targeted paths");
                    return;
                };
                if mode == ExecutionMode::LuaCommandPaged {
                    let nav_cwd = STACK::nav_cwd();
                    run_menu_lua_paged(&lua_cmd, &paths, nav_cwd.as_ref());
                } else {
                    let nav_cwd = STACK::nav_cwd();
                    run_menu_lua(&lua_cmd, &paths, nav_cwd.as_ref(), true);
                    if mode == ExecutionMode::MenuActionWait {
                        crate::utils::prompt::await_continue();
                    }
                }
                return;
            }
            let Some(path) = resolve_target(state, false) else {
                return;
            };
            let cmd = format_state_at(state.payload(), state, &path);
            if cmd.is_empty() {
                warn!("Empty formatted command");
                return;
            }
            let cwd = STACK::cwd();
            let vars = collect_exec_env(state, &path);

            let mut builder = build_exec_command(mode, &cmd, cwd, vars).unwrap();
            // Confirmed presets get their stderr forwarded through the terminal so
            // the handler can tell whether anything was written; every other
            // command writes to the terminal directly.
            if STORE::take::<ConfirmStderr>().is_some()
                && matches!(mode, ExecutionMode::Normal | ExecutionMode::Paged)
            {
                builder.stderr(Stdio::piped());
            }
            let Some(mut child) = builder._spawn() else {
                return;
            };
            let stderr_written = Arc::new(AtomicBool::new(false));
            if let Some(stderr) = child.stderr.take() {
                forward_stderr(stderr, Arc::clone(&stderr_written));
            }
            let ok = wait_exec(mode, &cmd, child);
            if stderr_written.load(Ordering::Relaxed) {
                await_continue();
            }
            if ok {
                db().bump_path(path.is_dir(), path);
            }
        });
    }

    pub fn register_execute_silent_handler(&mut self) {
        self.register_interrupt_handler(Interrupt::ExecuteSilent, move |state| {
            if state.payload().is_empty() {
                return;
            }
            let mode = match state
                .discriminant_payload
                .take()
                .and_then(ExecutionMode::from_discriminant_for_silent)
            {
                Some(x) => x,
                _ => ExecutionMode::Silent,
            };
            // menu action execution (discriminants 7/8): the payload is not a
            // command template — it is the action key or the command itself.
            // Fired without waiting, like the other silent modes. The targeted
            // paths are taken here on the main thread (STORE is thread-local).
            if let Some(lua_cmd) = menu_lua_command(mode, state.payload()) {
                let Some(paths) = STORE::take::<MenuCommandPaths>() else {
                    warn!("Menu action executed without targeted paths");
                    return;
                };
                let nav_cwd = STACK::nav_cwd();
                TASKS::spawn_blocking("menu lua", move || {
                    run_menu_lua(&lua_cmd, &paths, nav_cwd.as_ref(), false)
                });
                return;
            }
            let Some(path) = resolve_target(state, false) else {
                return;
            };
            let cmd = format_state_at(state.payload(), state, &path);
            if cmd.is_empty() {
                warn!("Empty formatted command");
                return;
            }

            let cwd = STACK::cwd();
            let vars = collect_exec_env(state, &path);

            match build_exec_command(mode, &cmd, cwd, vars) {
                Some(mut c) => {
                    if mode == ExecutionMode::Copy {
                        if let Some(contents) = c.read_to_string()._elog()
                            && !contents.is_empty()
                        {
                            clipboard::copy_text(contents, true);
                        };
                    } else if let Some(child) = c._spawn() {
                        if wait_exec(mode, &cmd, child) {
                            db().bump_path(path.is_dir(), path);
                        }
                    };
                }
                None => {}
            }
        });
    }

    /// Handles the core `Action::ExecuteAsync`/`Action::ExecuteThen`, which
    /// the render loop encodes as `2 * id` (continue regardless of exit
    /// status) / `2 * id + 1` (continue only on success) with `id >= 1`, so
    /// continuation payloads are always `>= 2`. [`COPY_COMMAND`] is left
    /// untouched for [`MMExt::register_copy_command_handler`].
    pub fn register_execute_async_handler(&mut self) {
        self.register_interrupt_handler(Interrupt::ExecuteAsync, move |state| {
            if state.payload().is_empty() {
                return;
            }
            let Some(path) = resolve_target(state, false) else {
                return;
            };
            let Some(payload) = state.discriminant_payload.take() else {
                return;
            };
            let cmd = format_state_at(state.payload(), state, &path);
            if cmd.is_empty() {
                warn!("Empty formatted command");
                return;
            }

            let cwd = STACK::cwd();
            let vars = collect_exec_env(state, &path);

            if payload < 2 {
                TASKS::spawn("execute copy", async move {
                    let mut builder = tokio_from_script(&cmd);
                    builder
                        .envs(vars)
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null());
                    if let Some(c) = cwd {
                        builder.current_dir(c);
                    }

                    let mut child = match builder.spawn() {
                        Ok(c) => c,
                        Err(e) => {
                            warn!("Failed to spawn copy command [{cmd}]: {e}");
                            return;
                        }
                    };

                    let mut text = String::new();
                    if let Some(mut stdout) = child.stdout.take()
                        && let Err(e) = stdout.read_to_string(&mut text).await
                    {
                        warn!("Failed to read copy command stdout [{cmd}]: {e}");
                    }

                    match child.wait().await {
                        Ok(s) if !s.success() => {
                            info!("Copy command [{cmd}] exited with {s}; copying stdout anyway");
                        }
                        Err(e) => {
                            warn!("Failed to wait on copy command [{cmd}]: {e}");
                        }
                        _ => {}
                    }

                    if !text.is_empty() {
                        clipboard::copy_text(text, true);
                    }
                });
                return;
            }

            let id = payload / 2;
            let require_success = payload % 2 == 1;
            // move the continuation closure out of the state before spawning
            let closure_opt = state.take_actions(id);

            let Some(closure) = closure_opt else {
                log::error!("No continuation slot for ExecuteAsync discriminant {payload}");
                return;
            };

            TASKS::spawn("execute async", async move {
                let mut builder = tokio_from_script(&cmd);
                builder
                    .envs(vars)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                if let Some(c) = cwd {
                    builder.current_dir(c);
                }

                let mut child = match builder.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        warn!("Failed to spawn async command [{cmd}]: {e}");
                        return;
                    }
                };

                match child.wait().await {
                    Ok(s) => {
                        info!("Async command [{cmd}] exited with {s}");
                        if !require_success || s.success() {
                            closure();
                        }
                    }
                    Err(e) => {
                        warn!("Failed to wait on async command [{cmd}]: {e}");
                    }
                }
            });
        });
    }

    pub fn register_become_handler(&mut self) {
        self.register_interrupt_handler(Interrupt::Become, move |state| {
            state.discriminant_payload = None;
            if state.payload().is_empty() {
                return;
            }
            let Some(path) = resolve_target(state, false) else {
                return;
            };
            let cmd = format_state_at(state.payload(), state, &path);
            if cmd.is_empty() {
                warn!("Empty formatted command");
                return;
            }

            let cwd = STACK::cwd();
            let vars = collect_exec_env(state, &path);

            build_exec_command(ExecutionMode::Normal, &cmd, cwd, vars)
                .unwrap()
                ._exec()
        });
    }

    pub fn register_print_handler(
        &mut self,
        print_handle: AppendOnly<String>,
        default_template: Option<String>,
        output_sep: String,
    ) {
        self.register_interrupt_handler(Interrupt::Print, move |state| {
            let Some(item) = state.current_raw() else {
                return;
            };
            let template = if state.payload().is_empty() {
                default_template.as_deref()
            } else {
                Some(state.payload().as_str())
            };
            emit_print(&print_handle, item, template, &output_sep);
        });
    }
}

// ------------------------------------------------------------------------

/// Format one item per `template` (falling back to the raw path) and emit:
/// tty → `print_handle` (flushed post-pick), piped → stdout directly.
///
/// Shared by the [`Interrupt::Print`] handler ([`MMExt::register_print_handler`])
/// and the accept hook built in [`crate::run::start::make_mm`].
pub fn emit_print(
    print_handle: &AppendOnly<String>,
    item: &PathItem,
    template: Option<&str>,
    output_sep: &str,
) {
    let mut display = if let Some(template) = template {
        format_item(template, item)
    } else {
        item.path.to_string_lossy().into()
    };

    if atty::is(atty::Stream::Stdout) {
        display.push_str(output_sep);
        print_handle.push(display);
    } else {
        use std::io::Write;
        print!("{}{}", display, output_sep);
        let _ = std::io::stdout().flush();
    }
}
