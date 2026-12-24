#![allow(unused_variables)]

use std::{
    cell::RefCell,
    collections::VecDeque,
    fmt::Display,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use ansi_to_tui::IntoText;
use cba::{
    bait::ResultExt,
    bath::PathExt,
    bo::{map_chunks, map_reader_lines, read_to_chunks},
    bog::{BogOkExt, BogUnwrapExt},
    bring::StrExt,
    broc::{CommandExt, display_sh_prog_and_args, has_any},
    unwrap,
};
use matchmaker::{SSS, message::RenderCommand, nucleo::injector::Injector};
use tokio::task::spawn_blocking;

use crate::run::state::GLOBAL::db;
use crate::{
    abspath::AbsPath,
    db::{DbTable, Entry},
    errors::DbError,
    find::{fd::build_fd_args, programs::collect_programs, walker::list_dir_entries},
    lua::call_transform,
    mount::{MountRegistry, MountStrategy},
    run::{
        FsAction,
        item::{EntryKind, PathItem},
        start::FsInjector,
        state::{GLOBAL, STACK, TASKS, TaskId, sort},
    },
    utils::probe::{MountTable, ProbeOutcome, probe_path_guarded},
    watcher::{WatchOptions, WatcherMessage},
};
use crate::{
    config::{GlobalConfig, StashViewKind},
    find::rg::{build_rg_args, is_inverted},
    run::{
        FsView,
        populate_rg::{BufItem, MultilineRgParser, flush_rg_buffer, process_rg_line},
        state::{RanRecache, STORE, ShouldNotAbortOnEmpty, TOAST, ToastStyle},
    },
};
use fist_types::filters::SortOrder;
use matchmaker::nucleo::{Color, Line, Span, Style};

/// Process-wide guard for the empty-registry toast during a mounts-view visit.
static MOUNTS_EMPTY_TOASTED: AtomicBool = AtomicBool::new(false);

/// Clear the empty-registry toast guard, so the next populate reports an empty
/// mounts view again (called when the view is entered).
pub fn reset_mounts_empty_toast() {
    MOUNTS_EMPTY_TOASTED.store(false, Ordering::Relaxed);
}

// todo: when do we need be able to restart after STOP
// todo: lowpri: this is like 1.2 slower than pure fd? Accept input is a bit sluggish? Cache to reduce disk reads?
// Doesn't block, uses tokio::spawn
impl FsView {
    pub fn populate(
        &self,
        injector: FsInjector,
        cfg: &GlobalConfig,
        _callback: impl FnOnce() + 'static + Send + Sync,
    ) -> Option<tokio::task::JoinHandle<anyhow::Result<()>>> {
        log::debug!("Populating: {self:?}");
        let toast_on_empty = GLOBAL::cfg().interface.toast_on_empty;

        let ret = match self {
            Self::Custom {
                cmd,
                stored,
                cwd,
                vis,
                watch,
                complete,
                tail_sep: delim,
                input_sep: record_sep,
                transform,
                ..
            } => {
                let vis = *vis;
                let watch_cmd = *watch && cmd.is_some();
                let home = crate::cli::paths::__home();
                let watch_dirs = Arc::new(Mutex::new(Vec::new()));
                let replay = |stored: &matchmaker::preview::AppendOnly<PathItem>| {
                    stored.map_to_vec(|item| {
                        if vis.post_nav_filter(&item.path) {
                            sort::store_sort_value(item, sort::get_sort().order);
                            let _ = injector.push(item.clone());
                        }
                    });
                };
                let stdout: Box<dyn Read + Send + Sync> = match cmd {
                    Some((prog, args)) => {
                        if complete.load(Ordering::SeqCst) && stored.is_some() {
                            if let Some(stored) = stored {
                                replay(stored);
                                if watch_cmd {
                                    let mut dirs = Vec::new();
                                    stored.map_to_vec(|item| {
                                        record_watch_parent(&mut dirs, &item.path, &home)
                                    });
                                    GLOBAL::send_watcher(WatcherMessage::Switch(
                                        dirs,
                                        WatchOptions {
                                            hidden: vis.hidden(),
                                            ignore: false,
                                            recursive: true,
                                        },
                                    ));
                                }
                            }
                            return None;
                        }

                        if let Some(stored) = stored {
                            stored.clear();
                        }
                        complete.store(false, Ordering::SeqCst);

                        log::info!("spawning: {}", display_sh_prog_and_args(prog, args));

                        let (child, stdout) = Command::new(prog)
                            .args(args)
                            .current_dir(cwd)
                            .spawn_piped()
                            ._ebog()?;
                        TASKS::register_child(TaskId::Populate, child);
                        Box::new(stdout)
                    }
                    None => {
                        if let Some(stored) = stored {
                            replay(stored);
                            if complete.load(Ordering::SeqCst) {
                                return None;
                            }
                        } else if complete.load(Ordering::SeqCst) {
                            return None;
                        }
                        Box::new(io::stdin())
                    }
                };

                let delim = *delim;
                let cwd = cwd.clone();
                let stored = stored.clone();
                let complete = complete.clone();
                let transform = transform.clone();
                let watch_dirs_f = watch_dirs.clone();

                map_reader(
                    stdout,
                    *record_sep,
                    move |line| {
                        // an empty record is the end-of-stream flush marker, not a path
                        if line.is_empty() {
                            return anyhow::Ok(());
                        }

                        let [first, raw_tail] = line.split_delim(delim);
                        let (path, display, tail) = if let Some(f) = transform.as_ref() {
                            let p = AbsPath::new_unchecked(first.abs(&cwd));
                            let (path, display, tail) = call_transform(f, &p, raw_tail)?;
                            // A missing path omits the entry from the listing.
                            let Some(path) = path else {
                                return anyhow::Ok(());
                            };
                            (
                                path,
                                display.unwrap_or_default(),
                                tail.unwrap_or_else(|| raw_tail.to_string()),
                            )
                        } else {
                            (first.to_string(), String::new(), raw_tail.to_string())
                        };
                        let mut item = PathItem::new_unchecked(path.abs(&cwd));
                        item.tail = Ok([tail, display]);
                        sort::store_sort_value(&item, sort::get_sort().order);
                        if let Some(stored) = &stored {
                            stored.push(item.clone());
                        };
                        if watch_cmd {
                            if let Ok(mut dirs) = watch_dirs_f.lock() {
                                record_watch_parent(&mut dirs, &item.path, &home);
                            }
                        }
                        if vis.post_nav_filter(&item.path) {
                            injector.push(item)?;
                        }
                        anyhow::Ok(())
                    },
                    move |count| {
                        if count == Some(0) {
                            GLOBAL::send_mm(RenderCommand::NoMatch);
                        }
                        if count.is_some() {
                            complete.store(true, Ordering::SeqCst);
                            if watch_cmd {
                                let dirs = watch_dirs
                                    .lock()
                                    .map(|mut dirs| std::mem::take(&mut *dirs))
                                    .unwrap_or_default();
                                GLOBAL::send_watcher(WatcherMessage::Switch(
                                    dirs,
                                    WatchOptions {
                                        hidden: vis.hidden(),
                                        ignore: false,
                                        recursive: true,
                                    },
                                ));
                            }
                        }
                    },
                )
            }

            Self::Find {
                cwd,
                complete,
                // input,
                // sort,
                vis,
                types,
                paths,
                fd_args,
                transform,
                ..
            } => {
                let vis = *vis;
                let cwd = cwd.clone();
                let threshold = cfg.views.find.max_refresh_items_threshold;
                let time_threshold = cfg.views.find.max_refresh_execution_time_threshold;
                let start_time = std::time::Instant::now();
                // `fdfind` is the name Debian and Ubuntu ship.
                let Some(prog) = has_any(&["fdfind", "fd"]).ebog("fd/fdfind not found on PATH")
                else {
                    return None;
                };
                let args = build_fd_args(&cwd, vis, types, paths, fd_args, &cfg.views.find.fd);

                log::info!("spawning: {}", display_sh_prog_and_args(&prog, &args));

                let extracting = crate::unzip::is_extracting(&cwd);
                let (child, stdout) = Command::new(prog)
                    .args(args)
                    .current_dir(&cwd)
                    .spawn_piped()
                    ._ebog()?;
                TASKS::register_child(TaskId::Populate, child);

                // not sure about this, but this kinda works to ensure only first run of fs will abort
                let abort_empty = STORE::get::<ShouldNotAbortOnEmpty>().is_none();
                if abort_empty {
                    STORE::set(ShouldNotAbortOnEmpty {});
                }

                let _complete = complete.clone();
                let _cwd = cwd.clone();
                let _vis = vis;
                let transform = transform.clone();
                map_reader(
                    stdout,
                    Some('\0'),
                    move |line| {
                        // an empty record is the end-of-stream flush marker, not a path
                        if line.is_empty() {
                            return anyhow::Ok(());
                        }

                        let item = if let Some(f) = transform.as_ref() {
                            let p = AbsPath::new_unchecked(line.abs(&cwd));
                            let (path, display, tail) = call_transform(f, &p, "")?;
                            // A missing path omits the entry from the listing.
                            let Some(path) = path else {
                                return anyhow::Ok(());
                            };
                            let mut item = PathItem::new(path, &cwd);
                            item.tail = Ok([tail.unwrap_or_default(), display.unwrap_or_default()]);
                            item
                        } else {
                            PathItem::new(line, &cwd)
                        };
                        let push = vis.post_fd_filter(&item.path);

                        if push {
                            sort::store_sort_value(&item, sort::get_sort().order);
                            injector.push(item)?;
                        }
                        anyhow::Ok(())
                    },
                    move |count| {
                        if count == Some(0) {
                            if abort_empty {
                                GLOBAL::send_mm(RenderCommand::NoMatch);
                            } else if toast_on_empty
                                && !extracting
                                && !crate::unzip::is_extracting(&_cwd)
                            {
                                TOAST::toast_empty();
                            }
                        }

                        // lowpri: theoretically this should be immune to triggering after view changes
                        // as push would Err but we should have a test
                        if let Some(c) = count
                            && ({ c == 0 || c < threshold } && {
                                time_threshold.is_zero() || start_time.elapsed() < time_threshold
                            })
                        {
                            GLOBAL::send_watcher(WatcherMessage::Switch(
                                vec![_cwd.inner()],
                                WatchOptions {
                                    hidden: _vis.hidden(),
                                    ignore: _vis.ignore(),
                                    recursive: true,
                                },
                            ));
                        }

                        _complete.store(true, Ordering::SeqCst);
                    },
                )
            }
            Self::Search {
                cwd,
                //
                vis,
                sort,
                //
                context,
                case,
                one_line,
                patterns,
                paths,
                rg,
                complete,
                fixed_strings,
                //
                filtering: _,
                input: _,
                is_initial,
            } => {
                let vis = *vis;
                let cwd = cwd.clone();
                let (prog, args) = (
                    "rg",
                    build_rg_args(
                        vis,
                        *sort,
                        *context,
                        *case,
                        *one_line,
                        *fixed_strings,
                        patterns,
                        paths,
                        rg,
                        &cfg.views.search.rg,
                    ),
                );
                let toast_on_empty = toast_on_empty && is_initial.take();
                let no_column = is_inverted(&args);

                log::info!("spawning: {}", display_sh_prog_and_args(prog, &args));

                let (child, stdout) = Command::new(prog)
                    .args(args)
                    .current_dir(&cwd)
                    .spawn_piped()
                    ._ebog()?;
                TASKS::register_child(TaskId::Populate, child);

                // Example output of rg 'command' --column --case-sensitive -C 2
                // src/components/settings/ClamshellMicrophoneSelector.tsx
                // 1-import React, { useState, useEffect } from "react";
                // 2-import { useTranslation } from "react-i18next";
                // 3:10:import { commands } from "@/bindings";
                // 4-import { Dropdown } from "../ui/Dropdown";
                // 5-import { SettingContainer } from "../ui/SettingContainer";
                // --
                // 30-      const checkIsLaptop = async () => {
                // 31-        try {
                // 32:32:          const result = await commands.isLaptop();
                // 33-          if (result.status === "ok") {
                // 34-            setIsLaptop(result.data);
                //
                // src/components/settings/PostProcessingSettingsApi/usePostProcessProviderState.ts
                // 1-import { useCallback, useMemo, useState } from "react";
                // 2-import { useSettings } from "../../../hooks/useSettings";
                // 3:10:import { commands, type PostProcessProvider } from "@/bindings";
                // 4-import type { ModelOption } from "./types";
                // 5-import type { DropdownOption } from "../../ui/Dropdown";
                // --
                // 82-      // Check Apple Intelligence availability before selecting
                // 83-      if (providerId === APPLE_PROVIDER_ID) {
                // 84:33:        const available = await commands.checkAppleIntelligenceAvailable();
                // 85-        if (!available) {
                // 86-          setAppleIntelligenceUnavailable(true);

                // with --no-heading:
                // --
                // node_modules/@babel/parser/CHANGELOG.md-487-![image](https://cloud.githubusercontent.com/assets/5233399/19420267/388f556e-93ad-11e6-813e-7c5c396be322.png)
                // node_modules/@babel/parser/CHANGELOG.md-488-
                // --

                // So : => present, - => context
                // empty line => next line is path
                // -- => context break

                // haven't yet tested multiline
                // possible extensions: seperate items for each context block, parsing blocks for line numbers

                let _complete = complete.clone();
                if *one_line {
                    map_reader_rg(
                        stdout,
                        *context,
                        &cwd,
                        no_column,
                        injector,
                        toast_on_empty,
                        complete.clone(),
                    )
                } else {
                    let mut parser = MultilineRgParser::new();
                    let cwd_ = cwd.clone();
                    let vis_ = vis;
                    let injector_ = injector.clone();

                    map_reader(
                        stdout,
                        None,
                        move |line| {
                            parser.process_line(line, &cwd_, no_column, vis_, |item| {
                                let _ = injector_.push(item);
                            })
                        },
                        move |count| {
                            if count == Some(0) {
                                if toast_on_empty {
                                    TOAST::toast_empty();
                                }
                            }
                            _complete.store(true, Ordering::SeqCst);
                        },
                    )
                }
            }
            Self::Files { sort, .. } => {
                let sort = *sort;

                tokio::spawn(async move {
                    let count =
                        Self::push_db_entries(DbTable::files, sort, &injector, |e, kind| {
                            let item = PathItem::new_unchecked(e.path.into());
                            item.set_kind(kind);
                            Some(item)
                        })
                        .await?;
                    if injector.is_closed() {
                        return Ok(());
                    }
                    if count == 0 && toast_on_empty {
                        TOAST::toast_empty();
                    }

                    Ok(())
                })
            }
            Self::Folders { sort, .. } => {
                let sort = *sort;
                let cwd = STACK::_cwd();

                tokio::spawn(async move {
                    let count =
                        Self::push_db_entries(DbTable::dirs, sort, &injector, move |e, kind| {
                            if matches!(sort, SortOrder::atime) && e.path == cwd {
                                return None;
                            }
                            let item = PathItem::new_unchecked(e.path.into());
                            item.set_kind(kind);
                            Some(item)
                        })
                        .await?;
                    if injector.is_closed() {
                        return Ok(());
                    }
                    if count == 0 && toast_on_empty {
                        TOAST::toast_empty();
                    }

                    Ok(())
                })
            }
            Self::Stash { stash_name, .. } => {
                let stash_name = stash_name.clone();
                let kind = cfg
                    .views
                    .stashes
                    .get(&stash_name)
                    .map(|s| s.kind)
                    .unwrap_or_default();
                tokio::spawn(async move {
                    // Transient stashes are in-memory; the other kinds are
                    // db-backed and prune/filter missing paths.
                    let entries = if matches!(kind, StashViewKind::Transient) {
                        crate::run::stash::mem_get(&stash_name)
                    } else {
                        let mut conn = db().get_conn(DbTable::stashes).await.elog()?;
                        conn.get_stash_entries(&stash_name).await.elog()?
                    };
                    if entries.is_empty() && toast_on_empty {
                        TOAST::toast_empty();
                    }

                    // with prune, nonexistent entries are collected and
                    // removed from the db after the loop
                    let sort_order = sort::get_sort().order;
                    let inj = injector.clone();
                    let to_prune = spawn_blocking(move || {
                        let mounts = MountTable::load();
                        let mut to_prune: Vec<AbsPath> = Vec::new();
                        for e in entries {
                            if inj.is_closed() {
                                return anyhow::Ok(Vec::new());
                            }
                            let entry_kind = if matches!(kind, StashViewKind::Transient) {
                                match probe_path_guarded(
                                    &mounts,
                                    e.stash.as_path(),
                                    false,
                                    None,
                                    &|| inj.is_closed(),
                                ) {
                                    ProbeOutcome::Found(k) => k,
                                    ProbeOutcome::Missing | ProbeOutcome::TimedOut => {
                                        EntryKind::File
                                    }
                                    ProbeOutcome::Cancelled => return anyhow::Ok(Vec::new()),
                                }
                            } else {
                                match probe_path_guarded(
                                    &mounts,
                                    e.stash.as_path(),
                                    false,
                                    None,
                                    &|| inj.is_closed(),
                                ) {
                                    ProbeOutcome::Found(k) => k,
                                    ProbeOutcome::Missing => {
                                        if matches!(kind, StashViewKind::Prune) {
                                            to_prune.push(e.stash.clone());
                                        }
                                        continue;
                                    }
                                    ProbeOutcome::TimedOut => continue,
                                    ProbeOutcome::Cancelled => return anyhow::Ok(Vec::new()),
                                }
                            };
                            let mut item = PathItem::new_unchecked(e.stash.into());
                            item.set_kind(entry_kind);
                            item.tail = Ok([e.tail, String::new()]);
                            sort::store_sort_value(&item, sort_order);
                            inj.push(item)?;
                        }
                        anyhow::Ok(to_prune)
                    })
                    .await??;

                    if injector.is_closed() {
                        return Ok(());
                    }
                    if !to_prune.is_empty() && !matches!(kind, StashViewKind::Transient) {
                        let mut conn = db().get_conn(DbTable::stashes).await.elog()?;
                        conn.remove_stash_entries(&stash_name, &to_prune)
                            .await
                            .elog()?;
                        log::debug!(
                            "Pruned {} missing entr{} from stash ({stash_name})",
                            to_prune.len(),
                            if to_prune.len() == 1 { "y" } else { "ies" },
                        );
                    }

                    Ok(())
                })
            }
            Self::Programs { sort, .. } => {
                let sort = *sort;
                let require_icon = cfg.views.programs.require_icon;
                let is_recaching = !STORE::contains::<RanRecache>();
                let ret = tokio::spawn(async move {
                    let count =
                        Self::push_db_entries(DbTable::programs, sort, &injector, |e, kind| {
                            let item = PathItem::new_program(e);
                            item.set_kind(kind);
                            Some(item)
                        })
                        .await?;
                    if injector.is_closed() {
                        return Ok(());
                    }

                    if toast_on_empty && count == 0 {
                        TOAST::toast_empty();
                        if is_recaching {
                            TOAST::msg(Line::from(vec![
                                Span::styled("Populating programs, ", ToastStyle::Normal),
                                Span::raw("please wait"),
                            ]));
                        }
                    }

                    Ok(())
                });
                if is_recaching {
                    STORE::set(RanRecache);
                    tokio::spawn(async move {
                        let mut entries =
                            spawn_blocking(move || collect_programs(require_icon)).await?;
                        // initial population in order
                        entries.sort_by(|a, b| a.name.cmp(&b.name));
                        let mut conn = db().get_conn(DbTable::programs).await.elog()?;
                        if conn.create_many(&entries).await? > 0 {
                            GLOBAL::send_action(FsAction::Reload);
                        }
                        anyhow::Ok(())
                    });
                }

                ret
            }
            // One row per registry entry, newest first. The status column
            // draws the glyph from the row's `MountState`; the row id rides
            // the payload so actions can resolve the registry row.
            Self::Mounts { .. } => {
                spawn_blocking(move || {
                    let rows = MountRegistry::rows_with_state();
                    if rows.is_empty() {
                        if crate::mount::discovery::visit_scanned() {
                            crate::mount::discovery::record_rendered(&rows);
                            if toast_on_empty && !MOUNTS_EMPTY_TOASTED.swap(true, Ordering::Relaxed)
                            {
                                TOAST::msg(Span::styled(
                                    "Nothing mounted",
                                    Style::new().fg(Color::DarkGray).italic(),
                                ));
                            }
                        }
                        return anyhow::Ok(());
                    }
                    MOUNTS_EMPTY_TOASTED.store(false, Ordering::Relaxed);
                    crate::mount::discovery::record_rendered(&rows);

                    for (row, state) in rows {
                        if injector.is_closed() {
                            return anyhow::Ok(());
                        }
                        // pre-set the kind: the renderer must never stat a
                        // destination that may be a hung remote mount. Failed
                        // rows without a live directory keep an empty item path
                        // so templating/preview fall back to mount info.
                        let live_failed_extract = row.strategy == MountStrategy::Extract
                            && state == crate::mount::MountState::Failed
                            && row.dest.as_deref().is_some_and(crate::unzip::is_live);
                        let has_path = row.dest.is_some()
                            && (state != crate::mount::MountState::Failed || live_failed_extract);
                        let mut item = match &row.dest {
                            Some(dest) if has_path => {
                                let item = PathItem::new_unchecked(dest.clone());
                                item.set_kind(EntryKind::Dir);
                                item
                            }
                            _ => {
                                let item = PathItem::new_unchecked(PathBuf::new());
                                item.set_kind(EntryKind::File);
                                item
                            }
                        };

                        if row.strategy == MountStrategy::Custom {
                            item.tail = Ok([String::new(), row.name]);
                        } else if !has_path {
                            let label = if row.name.is_empty() {
                                row.dest
                                    .as_deref()
                                    .unwrap_or(row.source.as_path())
                                    .to_string_lossy()
                                    .into_owned()
                            } else {
                                row.name.clone()
                            };
                            item.tail = Ok([String::new(), label]);
                        }
                        item.set_value(row.id);
                        item.set_mount_state(state);
                        injector.push(item)?;
                    }

                    anyhow::Ok(())
                })
            }

            Self::Nav {
                cwd,
                sort,
                vis,
                depth,
                complete,
                ..
            } => {
                let cwd = cwd.clone();
                let vis = *vis;
                let sort = *sort;
                let depth = *depth;
                let complete = complete.clone();
                let ignore_patterns = cfg.views.nav.ignore_patterns.clone();
                let sort_numeric_by_name = cfg.views.nav.sort_numeric_by_name;

                spawn_blocking(move || {
                    let extracting = crate::unzip::is_extracting(&cwd);
                    let mut empty = true;
                    let mut numeric_tracker = (sort_numeric_by_name && sort != SortOrder::name)
                        .then(NumericPrefixTracker::new);

                    for (path, kind) in list_dir_entries(&cwd, vis, depth, &ignore_patterns) {
                        if injector.is_closed() {
                            return anyhow::Ok(());
                        }
                        empty = false;
                        if let Some(tracker) = &mut numeric_tracker {
                            match path.file_name().and_then(|n| n.to_str()) {
                                Some(name) => tracker.push(name),
                                None => numeric_tracker = None,
                            }
                        }
                        let item = PathItem::new_unchecked(path);
                        item.set_kind(kind);
                        sort::store_sort_value(&item, sort::get_sort().order);
                        injector.push(item)?
                    }

                    if injector.is_closed() {
                        return anyhow::Ok(());
                    }

                    if empty {
                        if toast_on_empty && !extracting && !crate::unzip::is_extracting(&cwd) {
                            TOAST::toast_empty();
                        }
                    } else if numeric_tracker.is_some_and(|t| t.is_numeric()) {
                        GLOBAL::send_action(FsAction::AutoSortName(cwd));
                    }

                    complete.store(true, Ordering::Release);

                    anyhow::Ok(())
                })
            }
        };
        Some(ret)
    }

    /// Streams a db-backed view's rows into its injector as the existence
    /// filter runs. `make_item` maps each kept row and its probed [`EntryKind`];
    /// `None` drops the row without stopping the scan. Returns the number of
    /// rows accepted.
    async fn push_db_entries(
        table: DbTable,
        sort: SortOrder,
        injector: &FsInjector,
        mut make_item: impl FnMut(Entry, EntryKind) -> Option<PathItem> + Send + 'static,
    ) -> Result<usize, DbError> {
        let inj = injector.clone();
        GLOBAL::stream_db_entries(table, sort, injector, move |rank, e, kind| {
            make_item(e, kind)
                .map(|item| {
                    item.set_value(rank as u64);
                    inj.push(item).is_ok()
                })
                .unwrap_or(true)
        })
        .await
    }
}

fn common_prefix_len(
    a: &str,
    b: &str,
) -> usize {
    a.char_indices()
        .zip(b.chars())
        .take_while(|((_, ca), cb)| ca == cb)
        .last()
        .map(|((idx, ca), _)| idx + ca.len_utf8())
        .unwrap_or(0)
}

fn starts_with_prefix_then_digit(
    name: &str,
    prefix: &str,
) -> bool {
    name.strip_prefix(prefix)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| c.is_ascii_digit())
}

/// Computes the common prefix of the first two non-hidden entries with any
/// trailing ASCII digits trimmed, and checks whether every non-hidden entry
/// starts with that prefix followed by an ASCII digit.
struct NumericPrefixTracker {
    first: Option<String>,
    prefix: Option<String>,
    valid: bool,
}

impl NumericPrefixTracker {
    fn new() -> Self {
        Self {
            first: None,
            prefix: None,
            valid: true,
        }
    }

    fn push(
        &mut self,
        name: &str,
    ) {
        if !self.valid || name.starts_with('.') {
            return;
        }

        if let Some(prefix) = &self.prefix {
            if !starts_with_prefix_then_digit(name, prefix) {
                self.valid = false;
            }
            return;
        }

        let Some(first) = self.first.take() else {
            self.first = Some(name.to_string());
            return;
        };

        let len = common_prefix_len(&first, name);
        let prefix = first[..len].trim_end_matches(|c: char| c.is_ascii_digit());
        if starts_with_prefix_then_digit(&first, prefix)
            && starts_with_prefix_then_digit(name, prefix)
        {
            self.prefix = Some(prefix.to_string());
        } else {
            self.valid = false;
        }
    }

    fn is_numeric(&self) -> bool {
        self.valid && self.prefix.is_some()
    }
}

/// Record the parent directory of a listed path for custom-view watching.
/// Paths already under a recorded directory are covered; `home` and its
/// ancestors are excluded.
fn record_watch_parent(
    dirs: &mut Vec<PathBuf>,
    path: &Path,
    home: &Path,
) {
    if dirs.iter().any(|dir| path.starts_with(dir)) {
        return;
    }
    let Some(parent) = path.parent() else {
        return;
    };
    if home.starts_with(parent) {
        return;
    }
    dirs.retain(|dir| !dir.starts_with(parent));
    dirs.push(parent.to_path_buf());
}

pub fn map_reader<E: matchmaker::SSS + Display>(
    reader: impl Read + matchmaker::SSS,
    delimiter: Option<char>,
    mut f: impl FnMut(String) -> Result<(), E> + SSS,
    complete: impl FnOnce(Option<usize>) + SSS,
) -> tokio::task::JoinHandle<anyhow::Result<()>> {
    spawn_blocking(move || {
        let count = if let Some(c) = delimiter {
            map_chunks::<E>(read_to_chunks(reader, c), &mut f, true)
        } else {
            map_reader_lines::<E>(reader, &mut f, true)
        }
        ._elog();

        let _ = f(String::new());

        complete(count);
        log::info!("Command completed");
        anyhow::Ok(())
    })
}

// todo: lowpri: rg --null adds null byte after filepaths
pub fn map_reader_rg(
    reader: impl Read + matchmaker::SSS + 'static,
    context: [usize; 2],
    cwd: &Path,
    no_column: bool,
    injector: FsInjector,
    toast_on_empty: bool,
    complete: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<anyhow::Result<()>> {
    let cwd = cwd.to_path_buf();
    spawn_blocking(move || {
        let buffer = RefCell::new(VecDeque::<BufItem>::with_capacity(
            context[0] + context[1] + 1,
        ));

        let mut path_buffer = String::new();

        let count = map_reader_lines::<anyhow::Error>(
            reader,
            |line| {
                let failed_to_parse = |e| {
                    log::error!("ParseError: {e}: {line}");
                    Ok(())
                };

                if !line.contains('\0') {
                    if line == "--" {
                        let mut buf = buffer.borrow_mut();
                        flush_rg_buffer(context, &cwd, &mut buf, |item| {
                            let _ = injector.push(item);
                        });
                        return Ok(());
                    }
                    path_buffer.push_str(&line);
                    path_buffer.push('\n');
                    return Ok(());
                }

                let prefix = if path_buffer.is_empty() {
                    None
                } else {
                    Some(std::mem::take(&mut path_buffer))
                };

                let mut text = unwrap!(line.as_bytes().into_text(); |e| failed_to_parse(e));

                if text.lines.is_empty() {
                    return failed_to_parse("empty".into());
                }

                let mut buf = buffer.borrow_mut();
                process_rg_line(
                    text.lines.remove(0),
                    prefix.as_deref(),
                    context,
                    &cwd,
                    no_column,
                    &mut buf,
                    |item| {
                        let _ = injector.push(item);
                    },
                )?;

                Ok(())
            },
            true,
        )
        ._elog();

        if count == Some(0) {
            if toast_on_empty {
                TOAST::toast_empty();
            }
        } else {
            let mut buf = buffer.borrow_mut();
            flush_rg_buffer(context, &cwd, &mut buf, |item| {
                let _ = injector.push(item);
            });
        }

        complete.store(true, Ordering::SeqCst);

        log::info!("Command completed");
        anyhow::Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aliases::RenderCtx;
    use matchmaker::nucleo::{Column, Worker};
    use std::ffi::OsString;
    use std::sync::Mutex;

    static TEST_POPULATE_LOCK: Mutex<()> = Mutex::new(());

    fn init_test_env() {
        GLOBAL::init_test_senders();
    }

    fn test_worker() -> Worker<PathItem, RenderCtx> {
        Worker::new_with_data(
            [Column::new("_", |item: &PathItem, _: &RenderCtx| {
                item.render(None)
            })],
            0,
            RenderCtx::default(),
        )
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn test_custom_view_command_caching() {
        let _guard = TEST_POPULATE_LOCK.lock().unwrap();
        init_test_env();
        let worker = test_worker();
        let injector = worker.injector();
        let cfg = GlobalConfig::default();
        let cwd = AbsPath::new_unchecked(std::env::current_dir().unwrap());

        #[cfg(unix)]
        let cmd = Some((
            OsString::from("printf"),
            vec![OsString::from("line1\nline2\nline3\n")],
        ));
        #[cfg(windows)]
        let cmd = Some((
            OsString::from("cmd"),
            vec![
                OsString::from("/C"),
                OsString::from("echo line1& echo line2& echo line3"),
            ],
        ));

        let view = FsView::new_custom(
            cwd,
            Default::default(),
            cmd,
            true,
            false,
            SortOrder::none,
            None,
            None,
            None,
        );

        // First run: should spawn and populate
        let handle = view.populate(injector.clone(), &cfg, || {});
        assert!(handle.is_some());
        let _ = handle.unwrap().await;

        if let FsView::Custom {
            stored, complete, ..
        } = &view
        {
            assert!(complete.load(Ordering::SeqCst));
            assert!(stored.is_some());
            let items = stored
                .as_ref()
                .unwrap()
                .map_to_vec(|item| item.path.clone());
            assert_eq!(items.len(), 3);
        } else {
            panic!("Expected Custom view");
        }

        // Second run: since complete is true and stored is present, should return None (use cache)
        let handle2 = view.populate(injector.clone(), &cfg, || {});
        assert!(handle2.is_none());

        // Verify stored items remain intact
        if let FsView::Custom {
            stored, complete, ..
        } = &view
        {
            assert!(complete.load(Ordering::SeqCst));
            let items = stored
                .as_ref()
                .unwrap()
                .map_to_vec(|item| item.path.clone());
            assert_eq!(items.len(), 3);
        }
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn test_custom_view_command_regenerate_when_incomplete() {
        let _guard = TEST_POPULATE_LOCK.lock().unwrap();
        init_test_env();
        let worker = test_worker();
        let injector = worker.injector();
        let cfg = GlobalConfig::default();
        let cwd = AbsPath::new_unchecked(std::env::current_dir().unwrap());

        // Manually simulate an incomplete state with partial stored items
        #[cfg(unix)]
        let cmd = Some((
            OsString::from("printf"),
            vec![OsString::from("first\nsecond\n")],
        ));
        #[cfg(windows)]
        let cmd = Some((
            OsString::from("cmd"),
            vec![
                OsString::from("/C"),
                OsString::from("echo first& echo second"),
            ],
        ));

        let view = FsView::new_custom(
            cwd,
            Default::default(),
            cmd,
            true,
            false,
            SortOrder::none,
            None,
            None,
            None,
        );

        // Manually simulate an incomplete state with partial stored items
        if let FsView::Custom {
            stored, complete, ..
        } = &view
        {
            complete.store(false, Ordering::SeqCst);
            if let Some(stored) = stored {
                stored.push(PathItem::new_unchecked("/fake/path".into()));
            }
        }

        // Populate: should regenerate (clear stored and spawn command)
        let handle = view.populate(injector.clone(), &cfg, || {});
        assert!(handle.is_some());
        let _ = handle.unwrap().await;

        if let FsView::Custom {
            stored, complete, ..
        } = &view
        {
            assert!(complete.load(Ordering::SeqCst));
            let items = stored
                .as_ref()
                .unwrap()
                .map_to_vec(|item| item.path.clone());
            assert_eq!(items.len(), 2);
        }
    }

    #[test]
    fn test_record_watch_parent_tracks_minimal_parent_set() {
        let home = Path::new("/home/user");
        let mut dirs = Vec::new();

        record_watch_parent(&mut dirs, Path::new("/home/user/proj/a/file"), home);
        record_watch_parent(&mut dirs, Path::new("/home/user/proj/a/other"), home);
        assert_eq!(dirs, [PathBuf::from("/home/user/proj/a")]);

        record_watch_parent(&mut dirs, Path::new("/home/user/proj/b/file"), home);
        assert_eq!(
            dirs,
            [
                PathBuf::from("/home/user/proj/a"),
                PathBuf::from("/home/user/proj/b"),
            ]
        );

        record_watch_parent(&mut dirs, Path::new("/home/user/proj/file"), home);
        record_watch_parent(&mut dirs, Path::new("/home/user/direct"), home);
        record_watch_parent(&mut dirs, Path::new("/home/file"), home);
        record_watch_parent(&mut dirs, Path::new("/tmp/file"), home);
        assert_eq!(
            dirs,
            [PathBuf::from("/home/user/proj"), PathBuf::from("/tmp")]
        );
    }

    #[test]
    fn test_custom_view_store_disabled() {
        let cwd = AbsPath::new_unchecked(std::env::current_dir().unwrap());
        let view = FsView::new_custom(
            cwd,
            Default::default(),
            None,
            false,
            false,
            SortOrder::none,
            None,
            None,
            None,
        );

        if let FsView::Custom { stored, .. } = &view {
            assert!(stored.is_none());
        } else {
            panic!("Expected Custom view");
        }
    }

    fn check_numeric(names: &[&str]) -> bool {
        let mut tracker = NumericPrefixTracker::new();
        for name in names {
            tracker.push(name);
        }
        tracker.is_numeric()
    }

    #[test]
    fn test_numeric_prefix_tracker() {
        assert!(!check_numeric(&[]));
        assert!(!check_numeric(&["ep1.mkv"]));
        assert!(!check_numeric(&[".hidden", "ep1.mkv"]));
        assert!(check_numeric(&[".DS_Store", "01.txt", "02.txt", "10.txt"]));
        assert!(check_numeric(&["ep01.mkv", "ep02.mkv", "ep10.mkv"]));
        assert!(check_numeric(&["1a", "1b", "2c"]));
        assert!(!check_numeric(&["a", "a1", "a2"]));
        assert!(!check_numeric(&["ep1.mkv", "ep2.mkv", "notes.txt"]));
        assert!(!check_numeric(&["file_1.txt", "file_2.txt", "file_a.txt"]));
    }
}
