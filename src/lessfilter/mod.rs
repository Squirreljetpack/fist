#![allow(unused_variables)]

//! Match files to actions based on matching rules.
//! Based on a RuleMatcher implementation in the standalone file rule_matcher.rs.
pub mod action;
mod application_helper;
mod config;
pub mod file_rule;
mod helpers;
pub mod rule_matcher;
pub mod thumbnail;
#[cfg(target_os = "linux")]
mod xdg_icon;
pub use config::*;
pub(crate) use helpers::DEFAULT_EDITOR;
pub use helpers::{application_has_icon, editor_cmd, has_desktop_session};
pub mod env;
pub mod mime_helpers;

use arrayvec::ArrayVec;
use cba::bait::ResultExt;
use cba::bog::BogUnwrapExt;
use cba::{_trace, ebog, unwrap};
use cba::{
    bog::BogOkExt,
    broc::{CommandExt, has},
};
use std::ffi::OsString;
use std::io::IsTerminal;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cli::clap_tools::LessfilterCommand;
use crate::config::Config;
use crate::db::{DbTable, Pool};
use crate::errors::{CliError, DbError};
use crate::lessfilter::env::line_column;
use crate::lessfilter::helpers::{
    extract, fs_paged, print_image_metadata, show_header, show_simple_metadata,
};
use crate::pager;
use crate::spawn::{Opener, init_spawn_with, open_wrapped};
use crate::utils::formatter::format_path_shell;
use crate::{
    abspath::AbsPath,
    lessfilter::{
        action::{Action, CommandStrategy},
        file_rule::{FileData, FileRule},
        rule_matcher::RuleMatcher,
    },
};

// todo: if not read perm, add sudo
//

// this runs multiple commands, so it's more convenient for execute and preview to re-invoke this through :tools,
// ..although image protocols may necessitate adjustments
pub async fn handle(
    LessfilterCommand {
        preset,
        header,
        paths,
        mut args,
        record,
        tty,
        diagnose,
    }: LessfilterCommand,
    mut cfg: LessfilterConfig,
    app_cfg: &Config,
) -> i32 {
    if paths.is_empty() {
        return 2;
    }

    if diagnose {
        return run_diagnose(preset, paths, cfg);
    }

    let mut default = cfg.rules.get(Preset::Default).clone();
    let rules = cfg.rules.get_mut(preset);
    rules.append(&mut default);

    let mut any_file_succeeded = false;

    line_column::init_from_env();

    let path = &paths[0];
    let apath = AbsPath::new(path.clone());
    let data = FileData::new(apath.clone(), &cfg.settings, &cfg.categories);
    log::debug!("file data: {data:?}");

    let ActionEntry { rule, execution } = unwrap!(
        rules.get_best_match(path, data)
        .ebog(format!("No rule for {}", path.to_string_lossy()));
        2
    );

    if rule.is_empty() {
        return 2;
    }

    let mut ctx = OpenCtx {
        cfg: app_cfg,
        pool: None,
    };

    // An explicit `--record` overrides the preset-based policy: `true` records
    // regardless of `tracked_presets`, `false` suppresses recording for callers
    // that record the visit themselves. When omitted, a tracked preset records
    // the matched paths as a visit.
    if record.unwrap_or_else(|| cfg.settings.tracked_presets.contains(&preset)) {
        let _ = ctx.record_visit(&paths).await._elog();
    }

    // show header
    if header == Some(true) {
        show_header(path);
        any_file_succeeded = true;
    }
    log::debug!("rule found: {rule:?}");

    let rl = rule.len().saturating_sub(1);
    let mut thumb_out: Option<PathBuf> = None;

    for (i, action) in rule.iter().enumerate() {
        log::debug!("Action: {action:?}");

        let action_success = if let Action::Custom(s) = action {
            let Some(template) = cfg.actions.get(s) else {
                ebog!("The custom action '{s}' is not defined!");
                continue; // Note: This skip doesn't count as success/fail for execution logic
            };
            let script = format_path_shell(template, &AbsPath::new(path.clone()));

            let mut cmd = crate::utils::command::command_from_script(&script, false)
                .with_args(args.drain(..));
            if let Some(ref out) = thumb_out {
                cmd.env("FS_THUMB_OUT", out);
            }
            log::trace!("spawning custom: {script}");

            if i == rl {
                cmd._exec();
            }

            cmd.status()._ebog().is_some_and(|s| s.success())
        } else {
            let (strategies, perms) = action.to_progs(path, preset);
            let mut progs_success = true;

            let pl = (!strategies.is_empty()).then_some(strategies.len() - 1);

            for (pi, strategy) in strategies.into_iter().enumerate() {
                _trace!(strategy);
                let current_success = match strategy {
                    CommandStrategy::Header => {
                        if header.is_none() {
                            for p in &paths {
                                show_header(p)
                            }
                        }
                        true
                    }
                    CommandStrategy::Metadata(p) => {
                        paths.iter().all(|path| show_simple_metadata(path, pi == 0))
                    }
                    CommandStrategy::Pager { interactive, .. } => {
                        if has("mm") {
                            // a final pager step replaces this process, so the
                            // pager owns the terminal directly
                            if Some(pi) == pl && i == rl {
                                mm_pager(&paths, interactive)._exec();
                            }
                            mm_pager(&paths, interactive)
                                .status()
                                ._ebog()
                                .is_some_and(|s| s.success())
                        } else {
                            // no `mm` on PATH: page in-process
                            let mut ok = true;
                            for path in &paths {
                                if pager::page_file(path).is_err() {
                                    ok = false;
                                }
                            }
                            ok
                        }
                    }
                    CommandStrategy::Extract {
                        ref path,
                        interactive,
                        framed,
                    } => extract(
                        path,
                        cfg.settings.extract_mode.for_preset(preset),
                        interactive,
                        framed && header.is_none(),
                        framed,
                    ),
                    CommandStrategy::Raw(_) => paths
                        .iter()
                        .all(|path| pager::page_file(path)._elog().is_some()),

                    CommandStrategy::Image(p, options) => {
                        if fs_paged() {
                            print_image_metadata(&p);
                            true
                        } else {
                            let resolved = if thumbnail::is_previewable_image(&p) {
                                Some((p, None))
                            } else if let Some(thumb) = thumbnail::resolve_native_thumbnail(&p) {
                                Some((thumb.path, thumb.max_w))
                            } else {
                                thumb_out = thumbnail::session_cache_path(&p);
                                None
                            };
                            if let Some((display_path, max_w)) = resolved {
                                let merged_opts = match (max_w, options) {
                                    (Some(w), Some(o)) => {
                                        Some(format!("hfit=fill:{w} vfit=crop {o}"))
                                    }
                                    (Some(w), None) => Some(format!("hfit=fill:{w} vfit=crop")),
                                    (None, o) => o,
                                };
                                display_image(&display_path, merged_opts.as_deref())
                            } else {
                                false
                            }
                        }
                    }

                    CommandStrategy::ShowError(ref msg) => {
                        crate::utils::prompt::show_error(&[msg.as_str()]);
                        // preset commands the TUI does not watch hand control
                        // straight back, so their errors wait here instead
                        if !cfg.settings.confirm_errors.contains(&preset) {
                            crate::utils::prompt::await_continue();
                        }
                        true
                    }
                    CommandStrategy::SystemOpen => {
                        if cfg.settings.require_desktop_session_for_open && !has_desktop_session() {
                            false
                        } else {
                            let files: Vec<OsString> =
                                paths.iter().map(|p| p.as_path().into()).collect();
                            ctx.open(&files).await._elog().is_some()
                        }
                    }
                    // an empty command line renders nothing; not a failure
                    CommandStrategy::None => true,

                    CommandStrategy::Prog(prog, args) => {
                        if Some(pi) == pl && i == rl {
                            let mut cmd = Command::new(prog);
                            cmd.args(args).args(&paths[1..])._exec();
                        }

                        let mut cmd = Command::new(prog);
                        cmd.args(args).args(&paths[1..]);
                        cmd.status()._ebog().is_some_and(|s| s.success())
                    }
                };

                if !current_success {
                    progs_success = false;
                    if cfg.settings.early_exit {
                        break;
                    }
                }
            }
            progs_success
        };

        any_file_succeeded |= action_success;

        match execution {
            ActionExecution::Abort if !action_success => {
                log::debug!("Stopped due to Execution=Abort.");
                break;
            }
            ActionExecution::Until if action_success => {
                log::debug!("Stopped due to Execution=Until.");
                break;
            }
            _ => {
                // ActionExecution::All continues regardless
            }
        }
    }

    if any_file_succeeded { 0 } else { 1 }
}

/// Display an already-decodable image path: emit `<MM_IMAGE:N>` when stdout is
/// captured (and image features are enabled), or spawn `mm image` otherwise.
fn display_image(
    path: &Path,
    options: Option<&str>,
) -> bool {
    if !std::io::stdout().is_terminal() {
        #[cfg(any(feature = "image-defaults", feature = "image-all"))]
        {
            let bytes = path.as_os_str().as_encoded_bytes();
            let header = match options {
                Some(options) => format!("\x1e<MM_IMAGE:{}> {options}\n", bytes.len()),
                None => format!("\x1e<MM_IMAGE:{}>\n", bytes.len()),
            };
            let mut out = std::io::stdout();
            return out.write_all(header.as_bytes()).is_ok()
                && out.write_all(bytes).is_ok()
                && out.flush().is_ok();
        }
    }

    let mut cmd = Command::new("mm");
    cmd.args(["image", "--"]).arg(path);
    if let Some(options) = options {
        cmd.args(options.split_whitespace());
    }
    cmd.status()._ebog().is_some_and(|s| s.success())
}

/// `mm pager` for `paths`.
///
/// `interactive = true` sets `PG_INTERACTIVE=true` so `mm` owns `/dev/tty`
/// (or stderr) directly even when stdout is captured and renders images;
/// `interactive = false` sets `PG_IMAGE=false` so the rule table decides how
/// images render.
fn mm_pager(
    paths: &[PathBuf],
    interactive: bool,
) -> Command {
    let mut cmd = Command::new("mm");
    if interactive {
        cmd.env("PG_INTERACTIVE", "true");
    } else {
        cmd.env("PG_IMAGE", "false");
    }
    cmd.args(["pager", "--"]).args(paths);
    cmd
}

/// Lazily connected database handle for recording a tracked-preset visit.
struct OpenCtx<'a> {
    cfg: &'a Config,
    pool: Option<Pool>,
}

impl OpenCtx<'_> {
    async fn pool(&mut self) -> Result<&Pool, DbError> {
        if self.pool.is_none() {
            self.pool = Some(Pool::new_from_cfg(self.cfg).await?);
        }
        Ok(self.pool.as_ref().expect("pool initialized above"))
    }

    async fn record_visit(
        &mut self,
        paths: &[PathBuf],
    ) -> Result<(), DbError> {
        let pool = self.pool().await?;
        let mut conn = pool.get_conn(DbTable::files).await?;
        conn.push_files_and_folders(paths.iter().cloned().map(AbsPath::new))
            .await
    }

    /// Open files with the system opener. The visit is recorded by the tracked
    /// preset or by the calling process, so the opener runs without a connection.
    async fn open(
        &self,
        files: &[OsString],
    ) -> Result<(), CliError> {
        init_spawn_with(self.cfg.misc.spawn_with.clone());
        open_wrapped(None, Opener::system_detached(), files).await
    }
}

/// `--diagnose`: for each path, print the detected file data, the winning
/// rule with its score, and the commands that would run — without executing
/// anything.
fn run_diagnose(
    preset: Preset,
    paths: Vec<PathBuf>,
    mut cfg: LessfilterConfig,
) -> i32 {
    use cba::prints;

    let mut default = cfg.rules.get(Preset::Default).clone();
    let rules = cfg.rules.get_mut(preset);
    rules.append(&mut default);

    for path in &paths {
        let apath = AbsPath::new(path.clone());
        let data = FileData::new(apath.clone(), &cfg.settings, &cfg.categories);

        let mime = data.mime();
        let perms = data.permissions();
        prints!(
            format!("{}", path.display());
            format!(
                "  mime: {}  kind: {}  filetype: {}  size: {}  perms: {}{}{}",
                mime.mime
                    .as_ref()
                    .map(|m| m.to_string())
                    .unwrap_or_default(),
                mime.kind
                    .as_ref()
                    .map(|k| k.to_string())
                    .unwrap_or_default(),
                data.ft(),
                data.size()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                if perms[0] { 'r' } else { '-' },
                if perms[1] { 'w' } else { '-' },
                if perms[2] { 'x' } else { '-' },
            );
            format!("  preset: {preset}")
        );

        match rules.get_best_match_with_score(path, data) {
            Some((entry, score, rule)) => {
                prints!(format!("  matched rule (score {score}):"));
                for (score_part, rule_part) in rule {
                    prints!(format!("    {}", score_part.format(rule_part)));
                }
                prints!("  actions:".to_string());
                for action in entry.rule.iter() {
                    if let Action::Custom(key) = action {
                        let Some(template) = cfg.actions.get(key) else {
                            prints!(format!("    {action}: (custom action is not defined)"));
                            continue;
                        };
                        prints!(format!(
                            "    {action} -> {}",
                            format_path_shell(template, &apath)
                        ));
                        continue;
                    }
                    for strategy in action.to_progs(path, preset).0 {
                        prints!(format!(
                            "    {action} -> {}",
                            describe_strategy(strategy, path)
                        ));
                    }
                }
            }
            None => prints!("  no rule matched".to_string()),
        }

        prints!("");
    }

    0
}

/// One-line rendering of a resolved [`CommandStrategy`] for `--diagnose`.
fn describe_strategy(
    strategy: CommandStrategy,
    path: &Path,
) -> String {
    match strategy {
        CommandStrategy::Header => "<header>".to_string(),
        CommandStrategy::Metadata(p) => format!("<metadata {}>", p.display()),
        CommandStrategy::Pager {
            path, interactive, ..
        } => {
            if has("mm") {
                let env_prefix = if interactive {
                    "PG_INTERACTIVE=true"
                } else {
                    "PG_IMAGE=false"
                };
                format!("{env_prefix} mm pager -- {}", path.display())
            } else {
                format!("<pager fallback {}>", path.display())
            }
        }
        CommandStrategy::Extract { path, framed, .. } => {
            if framed {
                format!(
                    "<header> + <extract {}> + <metadata {}>",
                    path.display(),
                    path.display()
                )
            } else {
                format!("<extract {}>", path.display())
            }
        }
        CommandStrategy::Raw(p) => format!("<raw {}>", p.display()),
        CommandStrategy::ShowError(msg) => format!("<showerror \"{msg}\">"),
        CommandStrategy::Image(p, _) => format!("<image {}>", p.display()),
        CommandStrategy::SystemOpen => format!("<open {}>", path.display()),
        CommandStrategy::None => "<none>".to_string(),
        CommandStrategy::Prog(prog, args) => std::iter::once(prog)
            .chain(args)
            .map(|part| part.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" "),
    }
}

//-------------------------

#[derive(Default, Debug, Hash, PartialEq, Eq, Clone, serde::Serialize, serde::Deserialize)]
pub enum ActionExecution {
    /// Stop execution on failure
    Abort,

    #[default]

    /// Execute all actions
    All,

    /// Stop execution on success
    Until,
}

#[derive(Default, Debug, Hash, PartialEq, Eq, Clone, serde::Serialize)]
pub struct ActionEntry {
    rule: ArrayVec<Action, 10>,
    execution: ActionExecution,
}

pub type RulePreset = RuleMatcher<FileRule, ActionEntry>;
/// Struct representation of RulesConfig
#[derive(Debug, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RulesConfig {
    pub preview: RulePreset,
    pub display: RulePreset,
    pub extended: RulePreset,
    pub info: RulePreset,
    pub open: RulePreset,
    pub alternate: RulePreset,
    pub alternate2: RulePreset,
    pub edit: RulePreset,
    pub default: RulePreset,
}

/// Default impl
impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            preview: RuleMatcher::new(),
            display: RuleMatcher::new(),
            extended: RuleMatcher::new(),
            info: RuleMatcher::new(),
            open: RuleMatcher::new(),
            alternate: RuleMatcher::new(),
            alternate2: RuleMatcher::new(),
            edit: RuleMatcher::new(),
            default: RuleMatcher::new(),
        }
    }
}

impl RulesConfig {
    /// Getter by Preset enum
    pub fn get(
        &self,
        preset: Preset,
    ) -> &RulePreset {
        match preset {
            Preset::Preview => &self.preview,
            Preset::Display => &self.display,
            Preset::Extended => &self.extended,
            Preset::Info => &self.info,
            Preset::Open => &self.open,
            Preset::Alternate => &self.alternate,
            Preset::Alternate2 => &self.alternate2,
            Preset::Edit => &self.edit,
            Preset::Default => &self.default,
        }
    }

    /// Mutable getter
    pub fn get_mut(
        &mut self,
        preset: Preset,
    ) -> &mut RulePreset {
        match preset {
            Preset::Preview => &mut self.preview,
            Preset::Display => &mut self.display,
            Preset::Extended => &mut self.extended,
            Preset::Info => &mut self.info,
            Preset::Open => &mut self.open,
            Preset::Alternate => &mut self.alternate,
            Preset::Alternate2 => &mut self.alternate2,
            Preset::Edit => &mut self.edit,
            Preset::Default => &mut self.default,
        }
    }
}

#[cfg(test)]
mod tests;

// ---------------------------------------------------------------------------------

use serde::Deserialize;

impl<'de> Deserialize<'de> for ActionEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Action(ArrayVec<Action, 10>),
            Full {
                kind: ArrayVec<Action, 10>,
                #[serde(default)]
                execution: ActionExecution,
            },
        }

        match Repr::deserialize(deserializer)? {
            Repr::Action(kind) => Ok(ActionEntry {
                rule: kind,
                execution: ActionExecution::All,
            }),
            Repr::Full { kind, execution } => Ok(ActionEntry {
                rule: kind,
                execution,
            }),
        }
    }
}
