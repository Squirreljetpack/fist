use std::path::{Path, PathBuf};

use cba::{bath::PathExt, blaim};
use matchmaker::{
    nucleo::{Color, Span},
    render::MMState,
    ui::{Overlay, OverlayEffect, Rect},
};

use crate::{
    abspath::AbsPath,
    aliases::RenderCtx,
    config::StashViewKind,
    db::DbTable,
    menu::{MenuEvaluationContext, MenuSnapshot, MenuStrategy},
    run::{
        FsAction, FsView,
        item::{PathItem, short_display},
        queue::QUEUE,
        state::{
            GLOBAL, GLOBAL::db, MenuActionContext, MenuCommandPaths, MenuPrompt, MenuPromptTarget,
            PromptKind, STACK, STORE, TASKS, TOAST, ToastStyle, lessfilter_cfg,
        },
    },
};

use super::{
    MenuOverlay,
    items::{MenuItem, MenuOutcome, StaticMenuItem},
};

/// How a menu prompt was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptAcceptMode {
    Normal,
    Print,
    Paged,
}

/// A prompt open over the menu: its kind, the paths snapshotted with it, and
/// whether cancelling returns to the menu.
#[derive(Debug, Clone)]
pub(super) struct ActivePrompt {
    pub kind: PromptKind,
    pub paths: MenuPromptTarget,
    pub return_menu: bool,
}

/// The rename prompt for `path`: the input is prepopulated with the full path
/// and the cursor sits at the end of the file stem, so typing replaces the
/// name while the extension survives.
pub fn rename_prompt_for(path: &AbsPath) -> MenuPrompt {
    let filename = path.to_string_lossy().into_owned();
    let cursor = path
        .with_file_name(path.file_stem().unwrap_or_default())
        .to_string_lossy()
        .len();
    MenuPrompt::new(PromptKind::Rename)
        .title("Rename")
        .initial(filename)
        .cursor(cursor)
}

/// The extract prompt for `path`: the input is prepopulated with the
/// archive's sibling directory named after its stem (`foo.tar.gz` ->
/// `foo.tar`), so accepting immediately extracts beside the archive.
pub(super) fn extract_prompt_for(path: &AbsPath) -> MenuPrompt {
    let dest = path._parent().join(path.file_stem().unwrap_or_default());
    MenuPrompt::new(PromptKind::Extract).initial(dest.to_string_lossy())
}

pub(super) fn resolve_prompt_target(state: &mut MMState<'_, PathItem, RenderCtx>) -> AbsPath {
    crate::run::register::resolve_target(state, true)
        .or_else(STACK::cwd)
        .unwrap_or_else(STACK::_cwd)
}

pub(super) fn resolve_prompt_parent(state: &mut MMState<'_, PathItem, RenderCtx>) -> AbsPath {
    state
        .picker_ui
        .current_indexed()
        .map(|(_, p)| p.path._parent())
        .or_else(STACK::cwd)
        .unwrap_or_else(STACK::_cwd)
}

pub(crate) fn capture_prompt_target(
    state: &mut MMState<'_, PathItem, RenderCtx>
) -> MenuPromptTarget {
    MenuPromptTarget {
        target: resolve_prompt_target(state),
        parent: resolve_prompt_parent(state),
    }
}

/// If the process's current working directory is inside `path` (or equals
/// `path`), returns the relative path from `path` to the cwd.
/// Must be called while `path` still exists.
pub(crate) fn current_dir_suffix(path: &AbsPath) -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    if let Ok(rel) = cwd.strip_prefix(path.as_path()) {
        return Some(rel.to_path_buf());
    }
    match (cwd.canonicalize(), path.as_path().canonicalize()) {
        (Ok(can_cwd), Ok(can_path)) => can_cwd.strip_prefix(&can_path).ok().map(Path::to_path_buf),
        _ => None,
    }
}

/// The selected items, or the target when nothing is selected.
fn snapshot_targets(snapshot: MenuSnapshot) -> (Option<AbsPath>, Vec<AbsPath>) {
    let path = snapshot.target;
    let targets = if snapshot.selected.is_empty() {
        path.iter().cloned().collect()
    } else {
        snapshot.selected
    };
    (path, targets)
}

impl MenuOverlay {
    pub(super) fn set_prompt(
        &mut self,
        mut prompt: MenuPrompt,
        state: &mut MMState<'_, PathItem, RenderCtx>,
    ) {
        let paths = prompt
            .target
            .take()
            .unwrap_or_else(|| capture_prompt_target(state));
        self.active_prompt = Some(ActivePrompt {
            kind: prompt.kind,
            paths,
            return_menu: prompt.return_menu,
        });
        if !prompt.title.is_empty() {
            self.prompt.input.config.frame.title = prompt.title;
        }
        self.prompt.on_enable(&Rect::default(), state);

        if !prompt.initial.is_empty() {
            self.prompt.input.set_value(prompt.initial);
            self.prompt
                .input
                .inner
                .set(Option::<String>::None, prompt.cursor as u16);
        }
    }

    pub fn accept(
        &mut self,
        state: &mut MMState<'_, PathItem, RenderCtx>,
        print_flavor: bool,
    ) -> OverlayEffect {
        let Some(worker) = self.worker.as_ref() else {
            return OverlayEffect::Disable;
        };
        let Some((_, entry)) = worker.get_nth_indexed(self.results.index()) else {
            return OverlayEffect::Disable;
        };
        if print_flavor && !matches!(entry.item, MenuItem::Static(StaticMenuItem::Extract)) {
            return OverlayEffect::None;
        }
        let item = entry.item.clone();
        self.execute(item, state, print_flavor)
    }

    /// Run `item` on the current target, opening a prompt when the item
    /// returns one.
    pub(super) fn execute(
        &mut self,
        item: MenuItem,
        state: &mut MMState<'_, PathItem, RenderCtx>,
        print_flavor: bool,
    ) -> OverlayEffect {
        let snapshot = MenuSnapshot::capture(state);
        match item {
            MenuItem::Configured { action, .. } => self.run_configured(&action, snapshot),
            MenuItem::Static(item) => {
                // the listing can predate a cursor move (ReloadMenu) or a mount change:
                // re-check the listing precondition against live state
                if let Err(msg) = item.check(&snapshot) {
                    TOAST::notice(ToastStyle::Error, msg);
                    return OverlayEffect::None;
                }
                self.run_static(item, snapshot, state, print_flavor)
            }
        }
    }

    /// Apply a static menu item: open its prompt, keep the menu, or close it.
    fn run_static(
        &mut self,
        item: StaticMenuItem,
        snapshot: MenuSnapshot,
        state: &mut MMState<'_, PathItem, RenderCtx>,
        print_flavor: bool,
    ) -> OverlayEffect {
        let has_selection = !snapshot.selected.is_empty();
        let (path, targets) = snapshot_targets(snapshot);
        match item.action(path, targets, has_selection, print_flavor) {
            MenuOutcome::Prompt(prompt) => {
                self.set_prompt(prompt, state);
                OverlayEffect::None
            }
            MenuOutcome::Stay => OverlayEffect::None,
            MenuOutcome::Close => OverlayEffect::Disable,
        }
    }

    /// Run a configured menu action on the resolved target items.
    fn run_configured(
        &mut self,
        key: &str,
        snapshot: MenuSnapshot,
    ) -> OverlayEffect {
        let Some(action) = self.actions.as_deref().and_then(|actions| actions.get(key)) else {
            log::error!("Menu action not found: {key}");
            return OverlayEffect::None;
        };
        let lcfg = lessfilter_cfg();
        let ctx = MenuEvaluationContext::from_snapshot(snapshot, lcfg);
        if !ctx.is_applicable(action) {
            TOAST::notice(
                ToastStyle::Error,
                format!(
                    "Conditions not met for action '{}'",
                    action.display_name(key)
                ),
            );
            return OverlayEffect::None;
        }
        let targets = ctx.resolve_targets(action);
        if action.strategy == MenuStrategy::Action {
            let parsed = match action.parse_action() {
                Ok(parsed) => parsed,
                Err(e) => {
                    log::error!("Invalid MenuStrategy::Action {key:?}: {e}");
                    TOAST::notice(ToastStyle::Error, format!("Invalid action '{key}': {e}"));
                    return OverlayEffect::None;
                }
            };
            if matches!(parsed, matchmaker::action::Action::Custom(_)) {
                let parent = ctx
                    .snapshot
                    .cursor
                    .as_ref()
                    .map(|p| p._parent())
                    .or(ctx.snapshot.cwd);
                STORE::set(MenuActionContext {
                    targets,
                    target: ctx.snapshot.target,
                    parent,
                    from_menu: true,
                });
            }
            GLOBAL::send_action(parsed);
            return OverlayEffect::Disable;
        }
        // queue strategies need a target; the exec strategies may run with an
        // empty `paths` table
        if targets.is_empty()
            && matches!(
                action.strategy,
                MenuStrategy::Queue | MenuStrategy::QueueBatch(_) | MenuStrategy::Enqueue
            )
        {
            TOAST::notice(ToastStyle::Error, "Nothing to act on");
            return OverlayEffect::None;
        }
        let displays: Vec<Span<'static>> = targets.iter().map(|p| short_display(p, None)).collect();

        if GLOBAL::cfg().interface.bump_menu_action_paths {
            for path in &targets {
                db().bump_path(path.is_dir(), path.clone());
            }
        }

        match action.strategy {
            MenuStrategy::Action => unreachable!("handled above"),
            MenuStrategy::Queue => {
                QUEUE::enqueue(key.to_string(), targets);
                TOAST::push(ToastStyle::Normal, "Queued", displays);
            }
            MenuStrategy::Enqueue => {
                if let Some(index) = QUEUE::enqueue_one(key.to_string(), targets) {
                    QUEUE::dispatch(vec![index], ctx.snapshot.nav_cwd.clone());
                    TOAST::push(ToastStyle::Normal, "Started", displays);
                }
            }
            MenuStrategy::QueueBatch(n) => {
                // a zero batch size parses but chunks of size 0 are invalid
                let n = n.max(1);
                for chunk in targets.chunks(n) {
                    QUEUE::enqueue(key.to_string(), chunk.to_vec());
                }
                TOAST::push(ToastStyle::Normal, "Queued", displays);
            }
            MenuStrategy::Exec => {
                STORE::set(MenuCommandPaths::new_from(targets));
                GLOBAL::send_action(FsAction::MenuAction(key.to_string()));
            }
            MenuStrategy::ExecWait => {
                STORE::set(MenuCommandPaths::new_from(targets));
                GLOBAL::send_action(FsAction::MenuActionWait(key.to_string()));
            }
            MenuStrategy::ExecSilent => {
                STORE::set(MenuCommandPaths::new_from(targets));
                GLOBAL::send_action(FsAction::MenuActionSilent(action.command.clone()));
            }
            MenuStrategy::ExecPaged => {
                STORE::set(MenuCommandPaths::new_from(targets));
                GLOBAL::send_action(FsAction::MenuActionExecPaged(key.to_string()));
            }
        }

        if action.closes() {
            OverlayEffect::Disable
        } else {
            OverlayEffect::None
        }
    }

    pub(super) fn on_prompt_accept(
        &mut self,
        active: ActivePrompt,
        mode: PromptAcceptMode,
    ) -> OverlayEffect {
        match active.kind {
            PromptKind::New => {
                // Relative paths resolve against the current item's parent (same as NewFolder and Extract).
                let current_item_parent = active.paths.parent;
                let input = self.prompt.input.value();
                let into_dir = Path::new(&input).ends_in_separator();
                let dest = AbsPath::new_unchecked(Path::new(&input).abs(&current_item_parent));

                TASKS::spawn("create", async move {
                    // parents first, then an exclusive claim: an existing
                    // name is reported as skipped instead of truncated or
                    // silently merged
                    let reserved = if into_dir {
                        blaim::reserve_dir_all(&dest, blaim::ClaimPolicy::Strict).map(|_| ())
                    } else {
                        blaim::reserve_file_all(&dest, blaim::ClaimPolicy::Strict).map(|_| ())
                    };
                    match reserved {
                        Ok(()) => {
                            TOAST::SUSTAINED.push(
                                ToastStyle::Success,
                                "New",
                                [short_display(&dest, None)],
                            );
                        }
                        Err(blaim::ClaimError::Taken) => TOAST::push_skipped(),
                        Err(e) => {
                            log::error!("Failed to create {dest:?}: {e:?}");
                            TOAST::push(
                                ToastStyle::Error,
                                "Failed to create",
                                [short_display(&dest, None)],
                            );
                        }
                    }
                });
            }
            PromptKind::NewFolder => {
                let current_item_parent = active.paths.parent;
                let input = self.prompt.input.value();
                let dest = AbsPath::new_unchecked(Path::new(&input).abs(current_item_parent));
                let cd = Path::new(&input).ends_in_separator();

                TASKS::spawn("mkdir", async move {
                    // parents first, then an atomic claim on the final name:
                    // a taken name is reported instead of merged into
                    match blaim::reserve_dir_all(&dest, blaim::ClaimPolicy::default()) {
                        Ok(reserved) => {
                            if let Some(path) = reserved.into_path() {
                                TOAST::SUSTAINED.push(
                                    ToastStyle::Success,
                                    "New",
                                    [short_display(&path, None)],
                                );
                                if cd {
                                    GLOBAL::send_action(FsAction::Jump(vec![path]));
                                }
                            }
                        }
                        Err(blaim::ClaimError::Taken) => {
                            TOAST::push(
                                ToastStyle::Error,
                                "Already exists",
                                [short_display(&dest, None)],
                            );
                        }
                        Err(blaim::ClaimError::Io(e)) => {
                            log::error!("Failed to create {dest:?}: {e}");
                            TOAST::push(
                                ToastStyle::Error,
                                "Failed to create",
                                [short_display(&dest, None)],
                            );
                        }
                    }
                });
            }
            PromptKind::Rename => {
                let old_path = active.paths.target;
                if old_path.file_name().is_none() {
                    return OverlayEffect::None;
                }
                let input = self.prompt.input.value();
                let dest =
                    AbsPath::new_unchecked(Path::new(&input).abs(old_path.parent().unwrap()));

                if dest == old_path {
                    TOAST::push_skipped();
                    return OverlayEffect::None;
                }

                // Snapshot any relative process cwd before the move: the old path stops
                // existing on disk.
                let renames_process_cwd = current_dir_suffix(&old_path);
                let rename_stash_paths = GLOBAL::cfg().interface.rename_stash_paths;

                TASKS::spawn("rename", async move {
                    // reserve the target first: a taken name fails the
                    // rename instead of POSIX-replacing whatever is there;
                    // directories must claim a directory placeholder, or
                    // rename(2) fails with ENOTDIR against the file claim;
                    // missing destination parents are invented by the claim
                    // and repaid whenever the reservation is rolled back
                    let is_dir = std::fs::symlink_metadata(&old_path)
                        .map(|m| m.is_dir())
                        .unwrap_or(false);

                    let handle_claim_err = |e: blaim::ClaimError| match e {
                        blaim::ClaimError::Taken => {
                            TOAST::push(
                                ToastStyle::Error,
                                "Already exists",
                                [short_display(&dest, None)],
                            );
                        }
                        blaim::ClaimError::Io(e) => {
                            log::error!("Failed to rename target {dest:?}: {e}");
                            TOAST::push(
                                ToastStyle::Error,
                                "Failed to rename",
                                [short_display(&old_path, None)],
                            );
                        }
                    };

                    let replaced = if is_dir {
                        match blaim::replace_dir(&old_path, &dest, blaim::ClaimPolicy::Strict) {
                            Ok(None) => Ok(()),
                            Ok(Some(claim)) => {
                                claim.rollback();
                                Err(std::io::Error::other(
                                    "cross-device rename requires transfer engine",
                                ))
                            }
                            Err(e) => return handle_claim_err(e),
                        }
                    } else {
                        match blaim::replace_file(&old_path, &dest, blaim::ClaimPolicy::Strict) {
                            Ok(None) => Ok(()),
                            Ok(Some(claim)) => {
                                claim.rollback();
                                Err(std::io::Error::other(
                                    "cross-device rename requires transfer engine",
                                ))
                            }
                            Err(e) => return handle_claim_err(e),
                        }
                    };

                    match replaced {
                        Ok(()) => {
                            let new_display = dest.to_string_lossy().to_string().into();
                            TOAST::pair(
                                ToastStyle::Success,
                                "Renamed",
                                short_display(&old_path, None),
                                new_display,
                            );
                            db().rename_path(old_path.clone(), dest.clone(), rename_stash_paths);
                            if let Some(rel) = renames_process_cwd {
                                // the process's own working directory (or an ancestor) moved:
                                // follow it so relative paths and spawned commands resolve
                                let new_cwd = dest.as_path().join(rel);
                                if let Err(e) = std::env::set_current_dir(&new_cwd) {
                                    log::error!(
                                        "Failed to follow the renamed working directory {}: {e}",
                                        new_cwd.display()
                                    );
                                    TOAST::notice(
                                        ToastStyle::Warning,
                                        "Renamed the working directory; restart to refresh it.",
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            log::error!(
                                "Failed to rename {} to {}: {e}",
                                old_path.to_string_lossy(),
                                dest.to_string_lossy()
                            );
                            // the placeholder and invented ancestors were rolled back
                            TOAST::push(
                                ToastStyle::Error,
                                "Failed to rename",
                                [short_display(&old_path, None)],
                            );
                        }
                    }
                });
            }
            PromptKind::Jump => {
                let input = self.prompt.input.value();
                let input_path = Path::new(&input);
                if input_path.as_os_str().is_empty() {
                    return OverlayEffect::None;
                }
                // relative paths resolve against the current directory
                let dest = AbsPath::new_unchecked(input_path.abs(STACK::_cwd()));

                if dest.is_dir() {
                    GLOBAL::send_action(FsAction::Jump(vec![dest.into()]));
                } else {
                    TOAST::msg(
                        vec![
                            Span::styled(dest.to_string_lossy().to_string(), Color::Red),
                            Span::raw(" is not a valid directory!"),
                        ],
                        false,
                    );
                }
            }
            PromptKind::Execute => {
                let input = self.prompt.input.value();
                if input.trim().is_empty() {
                    return OverlayEffect::None;
                }
                GLOBAL::send_action(match mode {
                    PromptAcceptMode::Normal => FsAction::ExecuteWait(input),
                    PromptAcceptMode::Print => FsAction::ExecDetached(input),
                    PromptAcceptMode::Paged => FsAction::ExecPaged(input),
                });
            }
            PromptKind::Extract => {
                let input = self.prompt.input.value();
                if input.trim().is_empty() {
                    return OverlayEffect::None;
                }
                let source = active.paths.target;
                // Relative destinations resolve against the original parent directory, same as New/NewFolder.
                let dest = AbsPath::new_unchecked(Path::new(&input).abs(active.paths.parent));
                let label = short_display(&source, None);

                if mode == PromptAcceptMode::Print {
                    TOAST::push(ToastStyle::Normal, "Queued extract", [label]);
                    QUEUE::enqueue_with_data(
                        "extract".into(),
                        source,
                        dest.inner().into_os_string(),
                    );
                } else {
                    TASKS::spawn("extract", async move {
                        if let Err(e) = crate::unzip::extract_to(&source, dest.as_path()) {
                            log::error!("Failed to extract {}: {e}", source.to_string_lossy());
                            TOAST::push(ToastStyle::Error, "Failed to extract", [label]);
                        }
                    });
                }
            }
            PromptKind::SetAlias => {
                let path = active.paths.target;
                let alias = self.prompt.input.value();

                // in a stash view this edits the entry's tail column instead
                let stash_name = STACK::with_current(|p| match p {
                    FsView::Stash { stash_name, .. } => Some(stash_name.clone()),
                    _ => None,
                });

                if let Some(name) = stash_name {
                    let kind = GLOBAL::cfg()
                        .views
                        .stashes
                        .get(&name)
                        .map(|s| s.kind)
                        .unwrap_or_default();
                    let tail = alias.clone();
                    let path = path.clone();

                    if kind == StashViewKind::Transient {
                        // in-memory stash: nothing async needed
                        crate::run::stash::mem_set_tail(&name, &path, &tail);
                        GLOBAL::send_action(FsAction::Reload);
                    } else {
                        TASKS::spawn("set alias", async move {
                            match db().get_conn(DbTable::stashes).await {
                                Ok(mut conn) => {
                                    if let Err(e) = conn.set_stash_tail(&name, &path, &tail).await {
                                        log::error!("Error setting alias: {e}");
                                    }
                                }
                                Err(e) => {
                                    log::error!("Error getting connection: {e}");
                                }
                            }
                            GLOBAL::send_action(FsAction::Reload);
                        });
                    }
                } else {
                    let table = if path.is_dir() {
                        DbTable::dirs
                    } else {
                        DbTable::files
                    };

                    db().set_path_alias(path.clone(), alias.clone(), table);
                }

                if alias.is_empty() {
                    TOAST::push(
                        ToastStyle::Normal,
                        "Alias cleared",
                        [short_display(&path, None)],
                    );
                } else {
                    TOAST::push(
                        ToastStyle::Success,
                        "Alias set",
                        [short_display(&path, None)],
                    );
                }
            }
        }

        self.active_prompt = None;
        self.prompt.on_disable();
        OverlayEffect::Disable
    }
}
