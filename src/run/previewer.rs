use crate::{
    aliases::{MMState, RenderCtx},
    cli::paths::FS_TMP_DIR_ENV,
    lessfilter::thumbnail::session_tmp_for_children,
    mount::{MountRegistry, MountRow, MountState, MountStrategy, custom, health, sys},
    run::{FsMatchmaker, FsView, item::PathItem, state::STACK},
};
use cba::env_vars;
use log::warn;
use matchmaker::{
    AttachmentFormatter,
    config::{HelpDisplayConfig, ImageProtocol, PreviewerConfig},
    message::Event,
    nucleo::{Color, Line, Span, Style, Text},
    preview::previewer::{PreviewMessage, Previewer},
    use_formatter,
};
use ratatui::style::Modifier;

const LABEL_WIDTH: usize = 12;

/// Build a structured info preview for the highlighted mounts-view row when
/// preview templating fails (no live destination on disk).
fn mount_info_preview(state: &MMState<'_>) -> Option<Text<'static>> {
    if !STACK::with_current(|p| matches!(p, FsView::Mounts { .. })) {
        return None;
    }
    let item = state.current_raw()?;
    let id = item.value()?;
    let row = MountRegistry::get(id)?;
    let ms = row.state();
    Some(format_mount_info(&row, ms))
}

/// Pure mount-info preview formatter: renders only user-relevant mount facts
/// (status, kind, source/device/share, mountpoint/target, custom commands,
/// and quarantine cooldown).
pub(crate) fn format_mount_info(
    row: &MountRow,
    state: MountState,
) -> Text<'static> {
    let mut lines: Vec<Line<'static>> = Vec::new();

    // Header
    let title = if row.strategy == MountStrategy::Custom {
        row.name.clone()
    } else {
        let p = row.dest.as_deref().unwrap_or(row.source.as_path());
        p.file_name()
            .filter(|n| !n.is_empty())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.display().to_string())
    };
    lines.push(Line::from(Span::styled(
        title,
        Style::default().add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::default());

    let label = |name: &'static str| {
        Span::styled(
            format!("{name:<width$}", width = LABEL_WIDTH),
            Style::default().fg(Color::DarkGray),
        )
    };

    // Status
    let (glyph, status_text, status_color) = match state {
        MountState::Mounted => ("●", "Mounted", Color::Green),
        MountState::Pending => ("●", "Pending", Color::Cyan),
        MountState::Failed => match row.strategy {
            MountStrategy::Custom if row.dest.is_some() => ("●", "Target missing", Color::Red),
            MountStrategy::Extract if row.dest.as_deref().is_some_and(crate::unzip::is_live) => {
                ("●", "Failed (partial)", Color::Red)
            }
            _ => ("●", "Failed", Color::Red),
        },
        MountState::Unresponsive => ("●", "Unresponsive", Color::Yellow),
        MountState::Inactive => ("○", "Inactive", Color::DarkGray),
    };
    lines.push(Line::from(vec![
        label("Status"),
        Span::styled(
            format!("{glyph} {status_text}"),
            Style::default().fg(status_color),
        ),
    ]));

    // Kind
    let kind = match row.strategy {
        MountStrategy::Dmg => "Disk image",
        MountStrategy::Extract => "Archive extraction",
        MountStrategy::External => "External volume",
        MountStrategy::Remote => "Remote volume",
        MountStrategy::Custom => "Custom mount",
    };
    lines.push(Line::from(vec![label("Type"), Span::raw(kind)]));

    // Filesystem type
    if !row.fs_type.is_empty() {
        lines.push(Line::from(vec![
            label("Filesystem"),
            Span::raw(row.fs_type.clone()),
        ]));
    }

    // Last error diagnostic
    if let Some(err) = &row.last_error {
        let formatted = err.to_string();
        for (idx, line) in formatted.lines().enumerate() {
            lines.push(Line::from(vec![
                if idx == 0 {
                    label("Error")
                } else {
                    Span::raw(" ".repeat(LABEL_WIDTH))
                },
                Span::styled(line.to_string(), Style::default().fg(Color::Red)),
            ]));
        }
    }

    // Source / device / remote spec
    if !row.source.as_os_str().is_empty() {
        let src_label = match row.strategy {
            MountStrategy::External => "Device",
            MountStrategy::Remote => "Remote",
            _ => "Source",
        };
        lines.push(Line::from(vec![
            label(src_label),
            Span::raw(row.source.display().to_string()),
        ]));
    }

    // Destination / last known mountpoint
    if let Some(dest) = &row.dest {
        let dest_label = match (row.strategy, state) {
            (MountStrategy::Extract, _) => "Workdir",
            (MountStrategy::Custom, MountState::Failed) => "Target",
            (_, MountState::Inactive) => "Last mount",
            _ => "Mountpoint",
        };
        let mut spans = vec![label(dest_label), Span::raw(dest.display().to_string())];
        if row.strategy == MountStrategy::Custom && state == MountState::Failed {
            spans.push(Span::styled(" (missing)", Style::default().fg(Color::Red)));
        }
        lines.push(Line::from(spans));
    }

    // Custom commands
    if row.strategy == MountStrategy::Custom
        && let Some(cfg) = custom::get_config(&row.name)
    {
        if !cfg.mount.trim().is_empty() {
            lines.push(Line::from(vec![label("Mount"), Span::raw(cfg.mount)]));
        }
        if !cfg.unmount.trim().is_empty() {
            lines.push(Line::from(vec![label("Unmount"), Span::raw(cfg.unmount)]));
        }
        if !cfg.force_unmount.trim().is_empty() {
            lines.push(Line::from(vec![
                label("Force umount"),
                Span::raw(cfg.force_unmount),
            ]));
        }
        if !cfg.target.trim().is_empty() {
            lines.push(Line::from(vec![label("Target cmd"), Span::raw(cfg.target)]));
        }
    }

    // Unresponsive quarantine details
    if state == MountState::Unresponsive
        && let Some(dest) = row.dest.as_deref()
    {
        let cooldown = health::remaining_cooldown(dest).or_else(|| {
            let table = sys::cached_mount_table();
            table
                .non_local_mount(dest)
                .and_then(health::remaining_cooldown)
        });
        if let Some(rem) = cooldown {
            let text = if rem.is_zero() {
                "probe blocked in kernel".to_string()
            } else {
                format!("{}s remaining", rem.as_secs().max(1))
            };
            lines.push(Line::from(vec![
                label("Cooldown"),
                Span::styled(text, Style::default().fg(Color::Yellow)),
            ]));
        }
    }

    Text::from(lines)
}

/// Causes the program to display a preview of the active result.
/// The Previewer can be connected to [`Matchmaker`] using [`PickOptions::previewer`]
pub fn make_previewer(
    mm: &mut FsMatchmaker,
    mut previewer_config: PreviewerConfig,
    formatter: AttachmentFormatter<PathItem, RenderCtx>,
    help_factory: Box<dyn Fn(&HelpDisplayConfig) -> Text<'static> + Send + Sync>,
) -> Previewer {
    // A parser with no picker to draw into would turn `<MM_IMAGE>` output into raw
    // bytes, so header parsing follows the protocol setting.
    if mm.render_config.preview.image.protocol == ImageProtocol::None {
        previewer_config.images = false;
    }

    // initialize previewer
    let (previewer, tx) = Previewer::new(previewer_config.clone());
    let preview_tx = tx.clone();
    let formatter_clone = formatter.clone();
    let help_config = previewer_config.help.clone();

    // preview handler
    // important that PreviewSet events don't accidentally trigger this!
    mm.register_event_handler(
        Event::CursorChange | Event::PreviewChange | Event::Synced,
        move |state: &mut MMState<'_,>, _e| {
            // don't clobber previewset events
            if state.contains(Event::PreviewSet) {
                return;
            }

            if state.preview_visible() {
                if let Some(info) = mount_info_preview(state) {
                    if preview_tx.send(PreviewMessage::Set(info)).is_err() {
                        warn!("Failed to send mount info preview")
                    }
                } else {
                    let m = state.preview_payload().clone();
                    let cmd = use_formatter(&formatter, state, &m, None);
                    if !cmd.is_empty() {
                        // rg views: jump the preview to the match line
                        let target = STACK::in_rg()
                            .then(|| {
                                state
                                    .current_raw()
                                    .and_then(|item| item.loc())
                                    .map(|(line, _)| line as isize)
                            })
                            .flatten();
                        if let Some(p) = state.preview_ui {
                            p.set_target(target);
                            p.jump = Default::default();
                        };

                        let mut envs = state.make_env_vars();
                        let extra = env_vars!(
                            "COLUMNS" => state.previewer_area().map_or("0".to_string(), |r| r.width.to_string()),
                            "LINES" => state.previewer_area().map_or("0".to_string(), |r| r.height.to_string()),
                            FS_TMP_DIR_ENV => session_tmp_for_children(),
                        );
                        envs.extend(extra);
                        if let Some(t) = target {
                            envs.push(("HIGHLIGHT_LINE".to_string(), t.to_string()));
                            if let Some(item) = state.current_raw()
                                && let Some((_, col)) = item.loc()
                                && col != 0
                            {
                                envs.push(("HIGHLIGHT_COLUMN".to_string(), col.to_string()));
                            }
                        }

                        let msg = PreviewMessage::Run(cmd, envs);
                        if preview_tx.send(msg.clone()).is_err() {
                            warn!("Failed to send to preview: {}", msg)
                        }
                    } else if preview_tx.send(PreviewMessage::Stop).is_err() {
                        warn!("Failed to send to preview: stop")
                    }
                }
            } else if preview_tx.send(PreviewMessage::Stop).is_err() {
                warn!("Failed to send to preview: stop")
            }

            state.preview_set_payload = None; // reset None here instead of on consume so that ::Help can toggle
        },
    );

    mm.register_event_handler(Event::PreviewSet, move |state, _event| {
        if state.preview_visible() {
            let payload = state.preview_set_payload();
            log::trace!("Recieved PreviewSet: {payload:?}");
            let msg = match payload {
                Some(Err(m)) => {
                    let m = if m.to_string().trim().is_empty() {
                        help_factory(&help_config)
                    } else {
                        m
                    };
                    PreviewMessage::Set(m)
                }
                None => PreviewMessage::Unset,
                Some(Ok(template)) => {
                    let cmd = use_formatter(&formatter_clone, state, &template, None);
                    if cmd.is_empty() {
                        mount_info_preview(state)
                            .map(PreviewMessage::Set)
                            .unwrap_or(PreviewMessage::Stop)
                    } else {
                        let mut envs = state.make_env_vars();
                        let extra = env_vars!(
                            "COLUMNS" => state.previewer_area().map_or("0".to_string(), |r| r.width.to_string()),
                            "LINES" => state.previewer_area().map_or("0".to_string(), |r| r.height.to_string()),
                            FS_TMP_DIR_ENV => session_tmp_for_children(),
                        );
                        envs.extend(extra);
                        PreviewMessage::Run(cmd, envs)
                    }
                }
            };

            if tx.send(msg.clone()).is_err() {
                warn!("Failed to send: {}", msg)
            }
        }
    });

    previewer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mount::MountError;
    use std::path::PathBuf;

    #[test]
    fn mount_info_preview_shows_user_fields_without_internal_flags() {
        let row = MountRow::attached(
            PathBuf::from("/tmp/arch.iso"),
            PathBuf::from("/run/media/me/ARCH"),
        )
        .with_fs_type("iso9660")
        .with_error(Some(MountError::new("target is busy", Some(1))));
        let text = format_mount_info(&row, MountState::Inactive).to_string();
        assert!(text.contains("ARCH"));
        assert!(text.contains("Inactive"));
        assert!(text.contains("Disk image"));
        assert!(text.contains("iso9660"));
        assert!(text.contains("target is busy (exit 1)"));
        assert!(text.contains("/tmp/arch.iso"));
        assert!(text.contains("/run/media/me/ARCH"));
        assert!(!text.contains("cleanup"));
        assert!(!text.contains("ours"));
    }
}
