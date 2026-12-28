//! CLI command handlers
use cba::{bait::MaybeExt, bath::PathExt, broc::CommandExt, ibog, wbog};
use clap::Parser;
use globset::GlobBuilder;
use std::io::IsTerminal;
use std::{
    collections::HashSet,
    env::{current_dir, set_current_dir},
    io::{BufRead, Write},
    path::{MAIN_SEPARATOR_STR, Path, PathBuf},
    process::{Command, exit},
};

use cba::{
    _ibog,
    bait::ResultExt,
    bo::{load_type_or_default, write_str},
    bog::{BogOkExt, BogUnwrapExt},
    ebog, prints,
};

use super::{
    clap::*,
    clap_tools::*,
    mm_::mm_get,
    paths::{
        __cwd, actions_dir, actions_path, config_path, current_exe, lessfilter_cfg_path,
        mm_cfg_path, mounts_path, pager_cfg_path,
    },
};
use crate::{
    abspath::AbsPath,
    cli::{SubTool, clap_helpers::ListMode},
    config::Config,
    db::{
        Connection, DbTable, Pool,
        zoxide::{HistoryConfig, RetryStrat},
    },
    display::{display_entries, display_types_overview},
    errors::CliError,
    find::fd::{last_query_starts_with_dot, resolve_group_types},
    lessfilter::{self, LessfilterConfig},
    run::{
        FsView,
        mm_config::{MMConfig, get_mm_binds, get_mm_cfg},
        start,
        state::{InitialNoRelative, InitialPreserveWhitespaceInSearch, STORE},
    },
    shell::print_shell,
    spawn::{Opener, init_spawn_with, open_wrapped},
    utils::{
        formatter::format_path,
        path::{expand_follow, follow_symlink_chain, paths_base},
        prompt::{READ_TIMEOUT, confirm_prompt},
    },
};
use fist_types::filters::{SortOrder, Visibility};
use fist_types::{
    When,
    filetypes::{FileType, FileTypeArg},
    filters::PartialVisibility,
};

fn dump_config(cfg: &Config) {
    let lessfilter_cfg_path = lessfilter_cfg_path();
    if std::io::stdout().is_terminal() {
        macro_rules! init_config {
            ($path:expr, $asset:expr) => {
                let path = $path;
                if !path.exists() && write_str(path, include_str!($asset))._ebog().is_some() {
                    _ibog!("Wrote config to {}", path.to_string_lossy());
                }
            };
        }

        init_config!(config_path(), "../../assets/config/config.toml");
        init_config!(mm_cfg_path(), "../../assets/config/mm.toml");
        init_config!(pager_cfg_path(), "../../assets/config/pager.toml");
        #[cfg(windows)]
        init_config!(
            &lessfilter_cfg_path,
            "../../assets/config/win.lessfilter.toml"
        );
        #[cfg(not(windows))]
        init_config!(&lessfilter_cfg_path, "../../assets/config/lessfilter.toml");
        init_config!(actions_path(), "../../assets/config/actions.toml");
        init_config!(mounts_path(), "../../assets/config/mounts.toml");
    } else {
        let contents = toml::to_string_pretty(&cfg).expect("failed to serialize to TOML");
        let _ = std::io::stdout().write_all(contents.as_bytes());

        #[cfg(debug_assertions)]
        {
            std::io::stdout()
                .write_all(b"\n---------------- mm.toml ----------------\n")
                .unwrap();
            let mm_cfg = get_mm_cfg(mm_cfg_path(), cfg);
            let contents = toml::to_string_pretty(&mm_cfg).expect("failed to serialize to TOML");
            let _ = std::io::stdout().write_all(contents.as_bytes());
        }
    }
}

/// The matchmaker config for this run.
fn resolve_mm_cfg(
    _cli: &CliOpts,
    cfg: &Config,
) -> MMConfig {
    get_mm_cfg(mm_cfg_path(), cfg)
}

pub async fn handle_subcommand(
    cli: Cli,
    cfg: Config,
) -> Result<(), CliError> {
    log::debug!("{:?}", cli.subcommand);

    match cli.subcommand {
        SubCmd::Open(cmd) => handle_open(cli.opts, cmd, cfg).await,
        SubCmd::Files(cmd) => handle_files(cli.opts, cmd, cfg).await,
        SubCmd::Dirs(cmd) => handle_dirs(cli.opts, cmd, cfg).await,
        SubCmd::Default(cmd) => handle_default(cli.opts, cmd, cfg).await,
        SubCmd::Custom(cmd) => handle_custom(cli.opts, cmd, cfg).await,
        SubCmd::Tools(cmd) => handle_tools(cli.opts, cmd, cfg).await,
        SubCmd::Rg(cmd) => handle_rg(cli.opts, cmd, cfg).await,
    }
}

async fn handle_mounts(
    cli: CliOpts,
    cfg: Config,
) -> Result<(), CliError> {
    let pool = Pool::new_from_cfg(&cfg).await?;
    let mm_cfg = resolve_mm_cfg(&cli, &cfg);
    start(FsView::new_mounts(), cfg, mm_cfg, pool, cli).await
}

async fn handle_open(
    cli: CliOpts,
    cmd: OpenCmd,
    mut cfg: Config,
) -> Result<(), CliError> {
    let pool = Pool::new_from_cfg(&cfg).await?;

    // fs :o without files opens the programs view
    if cmd.files.is_empty() {
        cfg.global.interface.no_multi_print = !cfg.global.views.programs.multi;
        // the files ride on the programs view; the program picked there opens them
        let view =
            FsView::new_programs(cmd.files.into_iter().map(AbsPath::new_unchecked).collect());

        let mm_cfg = resolve_mm_cfg(&cli, &cfg);

        start(view, cfg, mm_cfg, pool, cli).await
    } else {
        let (raw, detach) = cli.output.opener_parts();
        let opener = Opener::parse_parts(raw, detach)?;
        if opener.prog.is_none() {
            init_spawn_with(cfg.misc.spawn_with);
        }

        let conn = pool.get_conn(DbTable::programs).await?;

        // a detached opener survives fs exiting
        open_wrapped(Some(conn), opener, &cmd.files).await
    }
}

// todo: partitioned info
async fn handle_info(
    cli: CliOpts,
    cmd: InfoCmd,
    cfg: Config,
) -> Result<(), CliError> {
    let limit = cmd.limit.unwrap_or(if cmd.minimal { 0 } else { 50 });
    let pool = Pool::new_from_cfg(&cfg).await?;

    if let Some(table) = cmd.table {
        let mut conn = pool.get_conn(table).await?;

        conn.switch_table(table);
        let mut entries = conn.get_entries_range(0, 0, cmd.sort).await?;
        if limit != 0 {
            entries.truncate(limit);
        }

        let template = cli.output.format.clone();
        let output_sep = cli.output.output_sep.clone().unwrap_or_else(|| "\n".into());
        if cmd.minimal {
            for entry in entries {
                print(&entry.path, &template, &output_sep);
            }
        } else {
            // `now` must match the SQL order-by reference time:
            // EMS uses `MAX(atime)`; wall-clock uses current time.
            let now = if cfg.history.lambda.is_some() {
                conn.get_max_atime().await?
            } else {
                jiff::Timestamp::now().as_second()
            };
            display_entries(&entries, cfg.history.lambda, now);
        }
    } else {
        println!("Config path: {}", config_path().display());
        println!("MM config path: {}", mm_cfg_path().display());
        println!("logs path: {}", cfg.log_path().display());
        println!();
    }

    Ok(())
}

/// Split a joined query into zoxide keywords.
fn keywords(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_owned).collect()
}

/// Point the view's accept keys at its sink, returning the explicit [`Opener`]
/// when `--opener` was given. Without `--opener`, the caller consumes stdout, so
/// accepting prints; with `--opener`, the opener consumes the selection directly.
fn sink_accept(
    cli: &CliOpts,
    cfg: &mut Config,
) -> Result<Option<Opener>, CliError> {
    let opener = cli
        .output
        .explicit_opener_parts()
        .map(|(raw, detach)| Opener::parse_parts(raw, detach))
        .transpose()?;
    cfg.global.interface.alt_accept = opener.is_none();
    cfg.global.interface.no_multi_print = opener.is_none();
    Ok(opener)
}

/// Accept the best match for `db_filter` without opening the interface by running
/// `opener` on it.
///
/// Returns false when nothing matched, leaving the caller to open the interface.
async fn accept_best(
    conn: Connection,
    table: DbTable,
    db_filter: &HistoryConfig,
    opener: Opener,
    spawn_with: &[String],
) -> Result<bool, CliError> {
    let Some(path) = conn.return_best_by_frecency(db_filter, table).await else {
        return Ok(false);
    };
    if opener.prog.is_none() {
        init_spawn_with(spawn_with.to_vec());
    }
    // the resolve already bumped the entry
    open_wrapped(None, opener, &[path.to_os_string()]).await?;
    Ok(true)
}

async fn handle_files(
    cli: CliOpts,
    cmd: FilesCmd,
    mut cfg: Config,
) -> Result<(), CliError> {
    if cmd.cd && cmd.list.is_some() {
        return Err(CliError::ConflictingFlags("cd", "list"));
    }
    let pool = Pool::new_from_cfg(&cfg).await?;

    if let Some(all) = cmd.list {
        if matches!(all, ListMode::All) {
            cfg.history.show_missing = true;
        }
        let mut conn = pool.get_conn(DbTable::files).await?;
        let db_filter = cfg.history.clone().with_keywords(keywords(&cmd.query));
        return super::list::db_list(
            &mut conn,
            DbTable::files,
            cmd.sort.unwrap_or_default(),
            &db_filter,
            all,
            &cli.output,
        )
        .await;
    }

    if cmd.cd {
        cfg.history.show_missing = false;
        let opener = sink_accept(&cli, &mut cfg)?;

        if !cmd.query.trim().is_empty() {
            let conn = pool.get_conn(DbTable::files).await?;
            let db_filter = cfg.history.clone().with_keywords(keywords(&cmd.query));

            match opener {
                Some(opener) => {
                    if accept_best(
                        conn,
                        DbTable::files,
                        &db_filter,
                        opener,
                        &cfg.misc.spawn_with,
                    )
                    .await?
                    {
                        return Ok(());
                    }
                }
                None => match conn
                    .print_best_by_frecency(&db_filter, DbTable::files)
                    .await
                {
                    // printed: the caller consumes it
                    RetryStrat::Next => return Ok(()),
                    // nothing to print
                    RetryStrat::None => {
                        return Err(CliError::MatchError(matchmaker::MatchError::NoMatch));
                    }
                    // the interface was asked for
                    RetryStrat::Search => {}
                },
            }
        }
    }

    let view = FsView::Files {
        sort: SortOrder::none,
        input: (cmd.query, 0),
    }
    .sort(
        cmd.sort
            .unwrap_or(cfg.global.views.files.default_sort.unwrap_or_default()),
    )?;

    let mm_cfg = resolve_mm_cfg(&cli, &cfg);
    start(view, cfg, mm_cfg, pool, cli).await
}

async fn handle_rg(
    cli: CliOpts,
    mut cmd: SearchCommand,
    mut cfg: Config,
) -> Result<(), CliError> {
    let mut vis = cmd.vis.into_resolved(
        cfg.global.views.search.default_visibility,
        cfg.smart_visibility.git_repo != When::Never,
    );

    if cfg.smart_visibility.ignored_targets && cmd.vis.ignore().is_none() {
        if fist_types::git::any_path_is_ignored(&cmd.paths) {
            vis.ignore = false;
        }
    }

    let sort = cmd.sort.unwrap_or(
        cfg.global
            .views
            .search
            .default_sort
            .unwrap_or(SortOrder::none),
    );

    if !FsView::search_sort_options().contains(&sort) {
        return Err(CliError::UnsupportedSort(sort.to_string(), "rg"));
    }

    if !cmd.no_read && !std::io::stdin().is_terminal() {
        let valid_paths = std::io::stdin()
            .lock()
            .lines()
            .map_while(Result::ok)
            .map(PathBuf::from);
        // .filter(|path| vis.filter(path));

        cmd.paths.extend(valid_paths);
    }
    if cmd.rebase {
        let base = paths_base(&cmd.paths);
        std::env::set_current_dir(&base)._ebog();
    }

    if cmd._no_heading_alias {
        cmd.one_line = Some(true);
    };
    cfg.global.views.search.one_line._take(cmd.one_line);
    let no_heading = cfg.global.views.search.one_line;

    let fixed_strings = cmd
        .fixed_strings()
        .unwrap_or(cfg.global.views.search.fixed_strings);

    if cmd.list {
        return super::list::rg_list(
            vis,
            sort,
            cmd.context.resolve(),
            cmd.case.resolve(),
            no_heading,
            fixed_strings,
            &cmd.patterns,
            &cmd.paths,
            &cmd.rg,
            &cfg,
            &cli.output,
        );
    };

    let pool = Pool::new_from_cfg(&cfg).await?;
    if cmd.preserve_whitespace {
        STORE::set(InitialPreserveWhitespaceInSearch);
    }

    let view = FsView::new_rg(
        AbsPath::initial(),
        sort,
        vis,
        cmd.paths,
        cmd.query,
        cmd.patterns,
        cmd.filtering,
        cmd.context.resolve(),
        cmd.case.resolve(),
        no_heading,
        fixed_strings,
        cmd.rg,
    );

    let mm_cfg = resolve_mm_cfg(&cli, &cfg);
    start(view, cfg, mm_cfg, pool, cli).await
}

async fn handle_dirs(
    cli: CliOpts,
    mut cmd: DirsCmd,
    mut cfg: Config,
) -> Result<(), CliError> {
    let pool = Pool::new_from_cfg(&cfg).await?;
    if cmd.cd && cmd.list.is_some() {
        return Err(CliError::ConflictingFlags("cd", "list"));
    }

    if cmd.cd {
        cfg.history.show_missing = false;
        let opener = sink_accept(&cli, &mut cfg)?;

        if !cmd.query.is_empty() {
            let conn = pool.get_conn(DbTable::dirs).await?;
            let db_filter = cfg.history.clone().with_keywords(cmd.query.clone());

            match opener {
                Some(opener) => {
                    if accept_best(
                        conn,
                        DbTable::dirs,
                        &db_filter,
                        opener,
                        &cfg.misc.spawn_with,
                    )
                    .await?
                    {
                        return Ok(());
                    }
                }
                None => {
                    let result = conn.print_best_by_frecency(&db_filter, DbTable::dirs).await;
                    match result {
                        RetryStrat::Next => return Ok(()),
                        RetryStrat::None if db_filter.refind != RetryStrat::Search => {
                            return Err(CliError::MatchError(matchmaker::MatchError::NoMatch));
                        }
                        _ => {
                            if matches!(result, RetryStrat::None) {
                                // since no match, truncating is more desirable
                                cmd.query.truncate(1);
                            }
                        }
                    }
                }
            }
        };

        // fallback to the interface when nothing matched
        STORE::set(InitialNoRelative);
    } else if let Some(all) = cmd.list {
        let mut conn = pool.get_conn(DbTable::dirs).await?;

        if matches!(all, ListMode::All) {
            cfg.history.show_missing = true;
        }
        let db_filter = cfg.history.clone().with_keywords(cmd.query.clone());

        return super::list::db_list(
            &mut conn,
            DbTable::dirs,
            cmd.sort.unwrap_or_default(),
            &db_filter,
            all,
            &cli.output,
        )
        .await;
    }

    let input = if !cmd.initial_input.is_empty() {
        (cmd.initial_input, 0)
    } else if !cmd.query.is_empty() {
        (cmd.query.join(" "), 0)
    } else {
        (String::new(), 0)
    };
    let view = FsView::Folders {
        sort: SortOrder::none,
        input,
    }
    .sort(
        cmd.sort
            .unwrap_or(cfg.global.views.dirs.default_sort.unwrap_or_default()),
    )?;

    let mm_cfg = resolve_mm_cfg(&cli, &cfg);
    start(view, cfg, mm_cfg, pool, cli).await
}

async fn handle_default(
    cli: CliOpts,
    mut cmd: DefaultCommand,
    mut cfg: Config,
) -> Result<(), CliError> {
    // check input
    if !cmd.types.is_empty() {
        if cmd
            .types
            .iter()
            .all(|x| matches!(x, FileTypeArg::Type(FileType::Directory)))
        {
            if cmd.vis.files {
                wbog!("Overriding vis.dirs to true due to -t d")
            }
            cmd.vis.set_files(false);
        }
        if cmd
            .types
            .iter()
            .all(|x| !matches!(x, FileTypeArg::Type(FileType::Directory)))
        {
            if cmd.vis.dirs {
                wbog!("Overriding vis.files to true due to -t")
            }
            cmd.vis.set_files(true);
        }
    }

    if cmd.cd && cmd.list {
        return Err(CliError::ConflictingFlags("cd", "list"));
    }

    // resolve custom `-t <group>` args against the lessfilter [categories] table
    let types = if cmd.types.iter().any(|t| matches!(t, FileTypeArg::Group(_))) {
        let lcfg: LessfilterConfig =
            load_type_or_default(lessfilter_cfg_path(), None, |s| toml::from_str(s));
        resolve_group_types(&cmd.types, &lcfg)
    } else {
        cmd.types.clone()
    };

    let pool = Pool::new_from_cfg(&cfg).await?;

    let view = if cmd.cd {
        if !cmd.fd.is_empty() && !cmd.paths.is_empty() {
            wbog!(
                "fd_args are not supported with --cd: to avoid confusion, specify all paths after --."
            )
        }
        cmd.paths.append(&mut cmd.fd); // fd opts are not supported
        cfg.global.interface.alt_accept = true;
        cfg.history.show_missing = false;

        let nav_view = cmd.paths.last().is_some_and(|s| {
            s.to_str().is_some_and(|s| {
                s.strip_prefix('.')
                    .is_some_and(|s| s == MAIN_SEPARATOR_STR || s == "/")
            })
        });

        // determine cwd
        let cwd = if cmd.paths.len() > 1
        // treat paths as zoxide args (since searching over multiple paths should be uncommon with --cd)
        {
            let conn = pool.get_conn(DbTable::dirs).await?;

            // the last path is the pattern, so determine the best match from keywords formed by all but the last
            let num_keywords = cmd.paths.len() - 1;

            let kw: Vec<String> = cmd
                .paths
                .drain(..num_keywords)
                .map(|f| f.to_string_lossy().into_owned())
                .collect();

            let db_filter = cfg.history.clone().with_keywords(kw.clone());

            match conn
                .return_best_by_frecency(&db_filter, DbTable::dirs)
                .await
            {
                None => {
                    if !matches!(db_filter.refind, RetryStrat::Search) && !cmd.list {
                        return Err(CliError::MatchError(matchmaker::MatchError::NoMatch));
                    } else {
                        ibog!("Started `fs :dir` due to `refind = Search`");
                        let sort = cmd.sort.unwrap_or(if nav_view {
                            cfg.global.views.nav.default_sort.unwrap_or_default()
                        } else {
                            Default::default()
                        });

                        let cmd = DirsCmd {
                            sort: Some(sort),
                            cd: true,
                            query: kw,
                            ..Default::default()
                        };
                        return handle_dirs(cli, cmd, cfg).await;
                    }
                }
                Some(p) => {
                    set_current_dir(&p)
                        .prefix("Failed to change directory")
                        ._elog();
                    p
                }
            }
        } else
        // if only the pattern is given, search from the current directory
        {
            if cmd.paths.is_empty() {
                cmd.paths.push(".".into()) // match all pattern
            };

            // the z shell function passes through here when the last provided argument
            // is `.`, `..` or `./`: the first two are fd patterns rooted at the cwd,
            // while `./` (nav_view) browses it
            AbsPath::new_unchecked(__cwd())
        };

        if nav_view {
            let vis = cmd
                .vis
                .into_resolved(
                    cfg.global.views.nav.default_visibility,
                    cfg.smart_visibility.git_repo != When::Never,
                )
                .enable_hidden_if_empty_otherwise(
                    &cwd,
                    cmd.vis.hidden().is_none() && cfg.smart_visibility.empty_folders,
                );

            FsView::new_nav(
                cwd,
                vis,
                cmd.sort
                    .unwrap_or(cfg.global.views.nav.default_sort.unwrap_or_default()),
            )
        } else
        // interactively search the best match
        {
            let vis = resolve_fd_visibility(cmd.vis, &cmd, &cfg);
            FsView::new_fd_full(cwd, vis, cmd.sort, types, cmd.paths, cmd.fd, cmd.transform)
        }
    } else if
    // any fd arg is specified
    !cmd.paths.is_empty()
        || !cmd.types.is_empty()
        || !cmd.vis.is_default()
        || !cmd.fd.is_empty()
    {
        // pattern specified
        let cwd = if cmd.paths.len() == 1 {
            // last item is a pattern; search from the cwd
            AbsPath::new_unchecked(__cwd())
        } else if cmd.paths.is_empty() {
            if !cmd.fd.iter().any(|x| x == "--glob" || x == "-g") {
                cmd.paths.push(".".into()); // match all pattern
            }
            AbsPath::new_unchecked(__cwd())
        } else {
            AbsPath::new_unchecked(if cfg.global.views.find.reduce_paths {
                paths_base(&cmd.paths[0..cmd.paths.len() - 1])
            } else {
                let ret = cmd.paths[0].abs(current_dir().__ebog());
                cmd.paths[0] = ".".into();
                ret
            })
        };

        // set the cwd determined above
        set_current_dir(&cwd)
            .prefix(format!("Failed to enter {}", cwd.to_string_lossy()))
            .__ebog();

        // bump paths in db
        let paths = cmd.paths[..cmd.paths.len().saturating_sub(1)].to_vec();

        let pool_clone = pool.clone();
        tokio::spawn(async move {
            if let Ok(mut conn) = pool_clone.get_conn(DbTable::dirs).await {
                for path in paths {
                    conn.bump_path(AbsPath::new(path), 1).await._elog();
                }
            }
        });

        if cmd.list {
            // mirror new_fd behavior
            let vis = resolve_fd_visibility(cmd.vis, &cmd, &cfg);
            return super::list::fd_list(&cwd, vis, &types, &cmd.paths, &cmd.fd, &cfg, &cli.output);
        };

        let vis = resolve_fd_visibility(cmd.vis, &cmd, &cfg);
        FsView::new_fd_full(cwd, vis, cmd.sort, types, cmd.paths, cmd.fd, cmd.transform)
    } else {
        let DefaultCommand { sort, .. } = cmd;
        let cwd = __cwd();
        let vis = cmd
            .vis
            .into_resolved(
                cfg.global.views.nav.default_visibility,
                cfg.smart_visibility.git_repo != When::Never,
            )
            .enable_hidden_if_empty_otherwise(
                cwd,
                cmd.vis.hidden().is_none() && cfg.smart_visibility.empty_folders,
            );

        if cmd.list {
            super::list::nav_list(
                cwd,
                vis,
                sort.unwrap_or_default(),
                &cfg.global.views.nav.ignore_patterns,
                &cli.output,
            );
            return Ok(());
        };

        FsView::new_nav(
            AbsPath::new_unchecked(cwd),
            vis,
            sort.unwrap_or(cfg.global.views.nav.default_sort.unwrap_or_default()),
        )
    };

    let mm_cfg = resolve_mm_cfg(&cli, &cfg);
    start(view, cfg, mm_cfg, pool, cli).await
}

async fn handle_custom(
    cli: CliOpts,
    cmd: CustomCommand,
    mut cfg: Config,
) -> Result<(), CliError> {
    let cmd_ = (!cmd.cmd.is_empty()).then(|| (cmd.cmd[0].clone(), cmd.cmd[1..].to_vec()));
    if cmd_.is_none() && std::io::stdin().is_terminal() {
        ebog!(":custom expects a command or piped stdin");
        return Err(CliError::Handled);
    }

    if cmd.cd {
        cfg.global.interface.alt_accept = true;
        cfg.history.show_missing = false;
        STORE::set(InitialNoRelative);
    };

    let pool = Pool::new_from_cfg(&cfg).await?;

    let sort = cmd.sort.unwrap_or_default();
    let cwd = AbsPath::new_unchecked(__cwd());

    let keep_store = cmd.store.unwrap_or(cmd_.is_none());
    let watch = cmd.watch.unwrap_or(cfg.global.views.custom.watch);
    let view = FsView::new_custom(
        cwd,
        Visibility::SHOW_ALL,
        cmd_,
        keep_store,
        watch,
        sort,
        cmd.transform,
        cmd.tail_sep,
        cmd.input_sep,
    );

    let mm_cfg = resolve_mm_cfg(&cli, &cfg);
    start(view, cfg, mm_cfg, pool, cli).await
}

async fn handle_tools(
    cli: CliOpts,
    ToolsCmd { tool, args, .. }: ToolsCmd,
    cfg: Config,
) -> Result<(), CliError> {
    let tool = if let Some(x) = tool {
        x
    } else {
        mm_get([
            SubTool::ShowBinds,
            SubTool::Liza { args: args.clone() },
            SubTool::Shell { args: args.clone() },
            SubTool::Lessfilter { args: args.clone() },
            SubTool::Bump { args: args.clone() },
            SubTool::Trash { args: args.clone() },
            SubTool::Types { args: args.clone() },
            SubTool::DiskSpace { args: args.clone() },
            SubTool::Links { args: args.clone() },
            SubTool::Info { args: args.clone() },
            SubTool::Mount,
            SubTool::Check,
            SubTool::Dump,
            SubTool::Paths,
        ])
        .await?
    };

    let executable_err_prefix = "Invalid executable path";

    match tool {
        SubTool::Check => {
            use crate::cli::check;
            let verbosity = cli.verbosity();
            let code = check::run(
                config_path(),
                mm_cfg_path(),
                lessfilter_cfg_path(),
                actions_path(),
                actions_dir(),
                mounts_path(),
                verbosity,
            );
            exit(code)
        }
        SubTool::Dump => {
            dump_config(&cfg);
            Ok(())
        }
        SubTool::Paths => {
            let prefix = crate::cli::paths::BINARY_FULL
                .to_uppercase()
                .replace('-', "_");
            println!("config: {}", config_path().display());
            println!("mm: {}", mm_cfg_path().display());
            println!("pager: {}", pager_cfg_path().display());
            println!("lessfilter: {}", lessfilter_cfg_path().display());
            println!("actions: {}", actions_path().display());
            println!("mounts: {}", mounts_path().display());
            println!("state: {}", cfg.state_dir.display());
            println!("cache: {}", cfg.cache_dir.display());
            println!("env overrides: {prefix}_CONFIG_DIR, {prefix}_STATE_DIR, {prefix}_CACHE_DIR");
            Ok(())
        }
        SubTool::Action(cmd) => {
            use crate::cli::action;
            let code = action::run(
                actions_path(),
                actions_dir(),
                action::Args {
                    name: cmd.name,
                    to: cmd.to,
                    paths: cmd.paths,
                },
            );
            exit(code)
        }
        SubTool::Info { mut args } => {
            let path = current_exe().basename();
            args.insert(0, format!("{path} :tool info").into());

            let cmd = InfoCmd::parse_from(args);

            handle_info(cli, cmd, cfg).await
        }
        SubTool::Mount => handle_mounts(cli, cfg).await,
        SubTool::ShowBinds => {
            let (binds, help) = get_mm_binds(mm_cfg_path());

            let help_str = matchmaker::binds::display_help(&binds, &help);
            prints!(help_str.to_string());
            Ok(())
        }
        SubTool::Liza { args } => crate::cli::liza::handle(args),
        SubTool::Shell { mut args } => {
            // note: this seems to already be the short path of the exe, not that im complaining
            let path = std::env::current_exe().prefix(executable_err_prefix)?;
            let path = path.to_str()._ebog(executable_err_prefix);
            args.insert(0, format!("{path} :tool shell").into());

            let cmd = ShellCommand::parse_from(args);

            print_shell(&cmd, path);
            Ok(())
        }
        SubTool::Lessfilter { mut args } => {
            // sidenote: clap maybe already strips the parent dir so the basename is superfluous
            let path = current_exe().basename();
            args.insert(0, format!("{path} :tool lessfilter").into());

            let cmd = LessfilterCommand::parse_from(args);

            let lcfg: LessfilterConfig =
                load_type_or_default(lessfilter_cfg_path(), None, |s| toml::from_str(s));

            let code = lessfilter::handle(cmd, lcfg, &cfg).await;

            exit(code)
        }
        SubTool::Bump { mut args } => {
            let path = current_exe().basename();
            args.insert(0, format!("{path} :tool bump").into());

            let BumpCommand {
                paths,
                count,
                glob: pattern,
                table,
                reset,
                prune,
            } = BumpCommand::parse_from(args);

            if prune {
                let glob = pattern.map(|p| GlobBuilder::new(&p).build().__ebog().compile_matcher());
                let tables = match table {
                    Some(t) => vec![t],
                    None => vec![DbTable::programs, DbTable::files, DbTable::dirs],
                };
                let mut total = 0u64;
                let mut conn = Pool::new_from_cfg(&cfg).await?.get_conn(tables[0]).await?;
                for &t in &tables {
                    conn.switch_table(t);
                    total += conn.prune_missing(count, glob.clone()).await?;
                }
                _ibog!("Pruned {total} missing entries.");
                return Ok(());
            }

            if reset {
                if let Some(table) = table {
                    let mut conn = Pool::new_from_cfg(&cfg).await?.get_conn(table).await?;
                    conn.reset_table().await?;
                    _ibog!("Deleted {table}");
                } else {
                    match std::fs::remove_file(cfg.db_path()) {
                        Ok(()) => _ibog!("Deleted {}", cfg.db_path().to_string_lossy()),
                        Err(e) => ebog!("Couldn't delete {}: {e}", cfg.db_path().to_string_lossy()),
                    }
                }
                return Ok(());
            }
            // silent errors
            if !paths.is_empty() {
                let mut conn = Pool::new_from_cfg(&cfg)
                    .await?
                    .get_conn(DbTable::dirs)
                    .await?;
                let mut entry_queue = Vec::with_capacity(paths.len());

                for path in paths {
                    if !path.exists() {
                        ebog!("{} does not exist!", path.to_string_lossy());
                        return Err(CliError::Handled);
                    }
                    // Removal resolves symlinks so all aliases of the target are deleted;
                    // bumping preserves the logical path (bump_path records realpath in `cmd`).
                    let path = if count == 0 {
                        AbsPath::new_canonical(path)
                    } else {
                        AbsPath::new(path)
                    };
                    // don't bump exclusions, but do remove them
                    if count != 0 && conn.is_excluded(&path) {
                        continue;
                    }
                    entry_queue.push(path)
                }

                if count == 0 {
                    let (dirs, files): (Vec<_>, Vec<_>) =
                        entry_queue.into_iter().partition(|x| x.is_dir());

                    // let dirs_removed = conn.remove_entries(&dirs).await?; // can't use this as it doesn't resolve symlinks
                    let dirs_removed = if dirs.is_empty() {
                        0
                    } else {
                        conn.remove_paths(&dirs).await?
                    };
                    let files_removed = if files.is_empty() {
                        0
                    } else {
                        conn.switch_table(DbTable::files);
                        conn.remove_paths(&files).await?
                    };

                    let mut msg = String::new();
                    if !files.is_empty() {
                        msg.push_str(&format!("{} files", files_removed));
                    }
                    if !dirs.is_empty() {
                        if !msg.is_empty() {
                            msg.push_str(" and ");
                        }
                        msg.push_str(&format!("{} directories", dirs_removed));
                    }

                    if !msg.is_empty() {
                        _ibog!("Removed {}.", msg);
                    }
                } else {
                    conn.bump_files_and_folders_n(entry_queue, count).await?;
                }
            } else {
                let table = table.unwrap_or(table.unwrap_or(DbTable::dirs));
                // glob is per-table
                let mut conn = Pool::new_from_cfg(&cfg).await?.get_conn(table).await?;

                let glob = GlobBuilder::new(&pattern.unwrap())
                    .build()
                    .__ebog()
                    .compile_matcher();

                let mut to_remove = Vec::new();

                let entries = conn
                    .get_entries(SortOrder::mtime, &cfg.history, table)
                    .await
                    .__ebog();

                let mut matched = 0;
                for e in entries {
                    if glob.is_match(&e.path) {
                        matched += 1;
                        if count == 0 {
                            to_remove.push(e.path.clone());
                        } else {
                            // `bump_entry` skips entries matching an exclude pattern
                            conn.bump_entry(&e, count).await._wlog();
                        }
                    }
                }

                log::debug!("Matched {matched} paths.");
                if count == 0 {
                    let removed_count = conn.remove_entries(&to_remove).await?;
                    _ibog!("Removed {removed_count} entries.");
                } else {
                    _ibog!("Matched {matched} paths.");
                }
            }

            Ok(())
        }
        SubTool::Types { mut args } => {
            let path = current_exe().basename();
            args.insert(0, format!("{path} :tool types").into());

            let TypesCommand { .. } = TypesCommand::parse_from(args);
            let lcfg: LessfilterConfig =
                load_type_or_default(lessfilter_cfg_path(), None, |s| toml::from_str(s));
            display_types_overview(&lcfg.categories);
            Ok(())
        }
        SubTool::DiskSpace { args } => super::ds::handle(args),
        SubTool::Links { args } => super::links::handle(args),
        SubTool::Trash { mut args } => {
            let path = current_exe().basename();
            args.insert(0, format!("{path} :tool trash").into());

            let TrashCommand {
                paths,
                quiet,
                force,
                follow,
                abort,
            } = TrashCommand::parse_from(args);

            if paths.is_empty() {
                ebog!("No paths provided.");
                return Err(CliError::Handled);
            }

            // `--follow show`: dry-run. Display each symlink chain (one indent per level)
            // for inputs that are symlinks, then print counts and exit without trashing.
            if matches!(follow, Some(FollowMode::Show)) {
                let original: HashSet<PathBuf> = paths.iter().cloned().collect();
                let mut linked_unique: HashSet<PathBuf> = HashSet::new();
                for p in &paths {
                    let chain = follow_symlink_chain(p);
                    if chain.is_empty() {
                        continue;
                    }
                    println!("{}", p.display());
                    for (i, target) in chain.iter().enumerate() {
                        let indent = " ".repeat(2 * (i + 1));
                        println!("{indent}{}", target.display());
                        let target_pb =
                            <crate::abspath::AbsPath as AsRef<Path>>::as_ref(target).to_path_buf();
                        if !original.contains(&target_pb) {
                            linked_unique.insert(target_pb);
                        }
                    }
                }
                let linked = linked_unique.len();
                println!("{} inputs, {linked} linked", paths.len());
                return Ok(());
            }

            // `--follow default|recursive`: rebuild the path list according to the mode,
            // preserving first-occurrence order. `default` swaps each symlink for its
            // immediate target; `recursive` queues every symlink in each chain in
            // reverse order (chain-end first, original input last).
            let paths: Vec<PathBuf> = match follow {
                Some(FollowMode::Default) => expand_follow(paths, false),
                Some(FollowMode::Recursive) => expand_follow(paths, true),
                _ => paths,
            };

            use crate::utils::trash::trash;

            let mut failed: Vec<PathBuf> = Vec::new();
            let mut skipped = 0;

            for p in &paths {
                if !abort && !p.exists() {
                    skipped += 1;
                    continue;
                }
                match trash(p) {
                    Ok(()) => {
                        _ibog!("Trashed: {}", p.to_string_lossy());
                    }
                    Err(e) => {
                        ebog!("Failed to trash {}: {e}", p.to_string_lossy());
                        failed.push(p.clone());
                        if abort {
                            return Err(CliError::Handled);
                        }
                    }
                }
            }

            if skipped > 0 {
                wbog!("Skipped {skipped} nonexistant paths");
            }

            let should_prompt = std::io::stdin().is_terminal();

            if quiet || (!should_prompt && !force) {
                if failed.is_empty() {
                    exit(0);
                } else {
                    exit(1);
                }
            }

            if !failed.is_empty() {
                if !force {
                    if !confirm_prompt(
                        &format!("Force delete {} failed item(s)?", failed.len()),
                        READ_TIMEOUT,
                        vec!["y", "N"],
                    )
                    .await
                    .map(|x| x == 0)
                    .unwrap_or(false)
                    {
                        exit(0)
                    }
                }

                let mut delete_failed: Vec<PathBuf> = Vec::new();
                for p in &failed {
                    let res = if p.is_dir() {
                        std::fs::remove_dir_all(p)
                    } else {
                        std::fs::remove_file(p)
                    };
                    match res {
                        Ok(()) => {
                            _ibog!("Deleted: {}", p.to_string_lossy());
                        }
                        Err(e) => {
                            ebog!("Failed to delete {}: {e}", p.to_string_lossy());
                            delete_failed.push(p.clone());
                            if abort {
                                return Err(CliError::Handled);
                            }
                        }
                    }
                }

                if delete_failed.is_empty() {
                    ibog!("All items deleted.");
                    return Ok(());
                }

                // no prompt means we exit
                if force {
                    exit(1);
                }

                if !confirm_prompt(
                    &format!(
                        "Retry with sudo for {} failed item(s)?",
                        delete_failed.len()
                    ),
                    READ_TIMEOUT,
                    vec!["y", "N"],
                )
                .await
                .map(|x| x == 0)
                .unwrap_or(false)
                {
                    exit(1)
                }

                let mut sudo = Command::new("sudo")
                    .with_arg("rm")
                    .with_arg("-rf")
                    .with_args(&delete_failed);
                sudo._exec();
            } else if !quiet {
                ibog!("Trashed {} items.", paths.len());
            }
            Ok(())
        }
    }
}

pub fn print(
    path: &std::path::Path,
    template: &Option<String>,
    output_sep: &str,
) {
    let mut display = if let Some(template) = &template {
        format_path(template, &AbsPath::new(path))
    } else {
        path.to_string_lossy().into()
    };
    display.push_str(output_sep);
    print!("{display}")
}

// default ignore: apply when not explicit in cli -- this can work on the partial
// auto_enable hidden: when not explicit in cli
pub fn resolve_fd_visibility(
    cmd_vis: PartialVisibility,
    cmd: &DefaultCommand,
    cfg: &Config,
) -> Visibility {
    let mut vis = cmd_vis.into_resolved(
        cfg.global.views.find.default_visibility,
        cfg.smart_visibility.git_repo != When::Never,
    );

    let smart = cfg.smart_visibility;

    if last_query_starts_with_dot(&cmd.paths) {
        if smart.dot_query_show_hidden && cmd_vis.hidden().is_none() {
            vis.hidden = true;
        }
        if smart.dot_query_show_ignored && cmd_vis.ignore().is_none() {
            vis.ignore = false;
        }
    }

    if smart.ignored_targets && cmd_vis.ignore().is_none() {
        if fist_types::git::any_path_is_ignored(&cmd.paths) {
            vis.ignore = false;
        }
    }

    vis
}
