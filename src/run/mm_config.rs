use cba::bo::load_type_or_default;
use matchmaker::{
    binds::{BindMap, BindMapExt, ResolvedBindMap},
    collections::HiddenColumns,
    config::{
        HelpDisplayConfig, OverlayConfig, PartialQueryConfig, PartialStatusConfig, Percentage,
        PreviewSetting, PreviewerConfig, RenderConfig, TerminalConfig, TerminalLayoutSettings,
    },
    nucleo::nucleo,
};
use matchmaker_partial::Apply;
use ratatui::prelude::*;
use std::path::Path;

use super::{FsAction, binds::default_binds};

use crate::{
    config::Config,
    lessfilter::Preset,
    ui::{
        confirm_overlay::ConfirmConfig, item_options_overlay::ItemOptionsConfig,
        menu_overlay::MenuConfig, options_overlay::OptionsConfig,
        preview_menu_overlay::PreviewMenuConfig, prompt_overlay::PromptConfig,
        queue_overlay::QueueConfig, switch_view_overlay::SwitchMenuConfig,
    },
};
use fist_types::When;

// ------- MM config --------

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MMConfig {
    // configure the ui
    #[serde(default, flatten)]
    pub render: RenderConfig,

    // binds
    #[serde(default)]
    pub binds: BindMap<FsAction>,

    #[serde(default)]
    pub tui: TerminalConfig,

    // --- overlays ---
    /// Base overlay style
    #[serde(default)]
    pub overlay: OverlayConfig,

    /// Queue overlay
    #[serde(default)]
    pub queue: QueueConfig,
    /// Programs overlay
    #[serde(default)]
    pub programs: QueueConfig,
    /// Options overlay
    #[serde(default)]
    pub options: OptionsConfig,
    #[serde(default)]
    pub prompt: PromptConfig,
    #[serde(default)]
    pub menu: MenuConfig,
    /// View picker overlay
    #[serde(default)]
    pub switch_menu: SwitchMenuConfig,
    /// Preview context menu overlay
    #[serde(default)]
    pub preview_menu: PreviewMenuConfig,
    #[serde(default)]
    pub confirm: ConfirmConfig,
    /// Per-row queue item options overlay
    #[serde(default)]
    pub item_options: ItemOptionsConfig,

    /// Query bar frame while the prompt is locked.
    #[serde(default)]
    pub prompt_locked: PromptLockedConfig,

    /// Preview command handling (`<MM_IMAGE>` parsing, shell, debounce, ...)
    #[serde(default)]
    pub previewer: PreviewerConfig,

    // --- other ---
    #[serde(default)]
    pub help: HelpDisplayConfig,
}

impl Default for MMConfig {
    fn default() -> Self {
        let src = include_str!("../../assets/config/mm.toml");
        toml::from_str(src).unwrap()
    }
}

/// Render configuration overrides while the prompt is locked.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PromptLockedConfig {
    pub query: Option<PartialQueryConfig>,
    pub status: Option<PartialStatusConfig>,
}

pub const MATCHER_CONFIG: nucleo::Config = const { nucleo::Config::DEFAULT.match_paths() };

// -------------------------------------------------------------------------------------------

pub fn get_mm_binds(path: &Path) -> (ResolvedBindMap<FsAction>, HelpDisplayConfig) {
    let mut mm_cfg: MMConfig = load_type_or_default(path, None, |s| toml::from_str(s));
    mm_cfg.binds.extend_from(default_binds());

    (mm_cfg.binds.resolve_semantics(&[]), mm_cfg.help)
}

pub fn get_mm_cfg(
    path: &Path,
    cfg: &Config,
) -> MMConfig {
    let mut mm_cfg: MMConfig = load_type_or_default(path, None, |s| toml::from_str(s));
    mm_cfg.binds.extend_from(default_binds());

    // Render display
    let RenderConfig {
        ui,
        query: _,
        results,
        status,
        preview,
        footer: _,
        header: _,
        toast: _,
    } = &mut mm_cfg.render;

    // disable some configuration settings for consistency
    results.multi_prefix = results.multi_prefix.chars().next().unwrap_or('▌').into(); // single width
    results.right_align_last = true;
    results.stacked_columns = false;
    results.separator = Default::default();
    results.min_width = results.min_width.max(10);
    results.autoscroll.initial_preserved = 2;
    // loc column hidden by default (rg views only)
    results.hidden_columns = HiddenColumns::from_iter([2]);

    if cfg.mm.reverse.is_some() {
        ui.reverse = cfg.mm.reverse
    }

    if status.template.is_empty() {
        status.template = r#"\m/\t"#.to_string();
    }

    // Preview display

    preview.initial.index = None;
    preview.initial.percentage = Percentage::new(70);

    let command = Preset::Preview.to_command_string(When::Auto, true);
    if preview.layout.is_empty() {
        preview.layout = vec![PreviewSetting {
            command,
            ..Default::default()
        }]
    } else if preview.layout[0].command.is_empty() {
        preview.layout[0].command = command
    }

    let tui = &mut mm_cfg.tui;
    tui.preserve_tty_mode = true;
    // non-fullscreen by default
    if cfg.mm.fullscreen {
        tui.layout = None
    } else if tui.layout.is_none() {
        tui.layout = Some(TerminalLayoutSettings {
            percentage: Percentage::new(60),
            ..Default::default()
        })
    }
    #[cfg(debug_assertions)]
    {
        tui.clear_on_exit = false;
    }

    if let Err(p) = mm_cfg.options.base.frame {
        let mut full = mm_cfg.overlay.frame.clone();
        full.apply(p);
        mm_cfg.options.base.frame = Ok(full)
    }
    if let Err(p) = mm_cfg.menu.frame {
        let mut full = mm_cfg.overlay.frame.clone();
        full.apply(p);
        mm_cfg.menu.frame = Ok(full)
    }
    if let Err(p) = mm_cfg.switch_menu.frame {
        let mut full = mm_cfg.overlay.frame.clone();
        full.apply(p);
        mm_cfg.switch_menu.frame = Ok(full)
    }
    if let Err(p) = mm_cfg.preview_menu.frame {
        let mut full = mm_cfg.overlay.frame.clone();
        full.apply(p);
        mm_cfg.preview_menu.frame = Ok(full)
    }
    if let Err(p) = mm_cfg.queue.frame {
        let mut full = mm_cfg.overlay.frame.clone();
        full.apply(p);
        mm_cfg.queue.frame = Ok(full)
    }
    if let Err(p) = mm_cfg.programs.frame {
        let mut full = mm_cfg.overlay.frame.clone();
        full.apply(p);
        mm_cfg.programs.frame = Ok(full)
    }
    if let Err(p) = mm_cfg.confirm.frame {
        let mut full = mm_cfg.overlay.frame.clone();
        if p.style.as_ref().is_none_or(|s| s.modifier.is_empty()) {
            full.style.modifier = Modifier::ITALIC;
        }
        full.apply(p);
        mm_cfg.confirm.frame = Ok(full)
    }

    if let Err(p) = mm_cfg.item_options.frame {
        let mut full = mm_cfg.overlay.frame.clone();
        full.apply(p);
        mm_cfg.item_options.frame = Ok(full)
    }

    log::debug!("Final: {mm_cfg:?}");

    mm_cfg
}
