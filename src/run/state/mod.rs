#![allow(non_snake_case)]
use std::sync::{Arc, OnceLock};

use crate::{
    cli::paths::{actions_dir, actions_path},
    db::zoxide::HistoryConfig,
    menu::MenuActions,
};

pub mod dir_probe;
pub mod sort;
mod stack;
pub use stack::*;
pub mod context;
mod temp;
pub mod toast;
pub use toast::{TOAST, ToastFlags, ToastStyle};
pub mod ui;
pub use temp::*;

pub mod GLOBAL;
pub mod tasks;
pub use tasks::{TASKS, TaskId};

// ------------- TRACKING -----------------------

pub static DB_FILTER: OnceLock<HistoryConfig> = OnceLock::new();
/// The user's custom menu actions, loaded on first use so an invocation that
/// never needs them does not read the actions files. Read from the queue
/// worker thread too — [`crate::run::queue::QueueItem::execute`] looks up the
/// action's command under `TASKS::spawn_blocking` — so it is a process-global,
/// thread-safe `OnceLock` rather than a thread-local.
pub static MENU_ACTIONS: OnceLock<Arc<MenuActions>> = OnceLock::new();

/// The menu actions, loading them on first use. A broken file is skipped,
/// keeping the rest, and reported as a toast: the load runs on the first menu
/// open, when a warning on stderr would land in the middle of the screen.
pub fn menu_actions() -> &'static Arc<MenuActions> {
    MENU_ACTIONS.get_or_init(|| {
        let (actions, errors) = MenuActions::load_all(actions_path(), actions_dir(), true);
        for error in errors {
            // a toast renders one line, but a TOML error is several
            TOAST::notice(
                ToastStyle::Warning,
                error.split_whitespace().collect::<Vec<_>>().join(" "),
            );
        }
        Arc::new(actions)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::config::GlobalConfig;
    use crate::db::Pool;
    use crate::run::{FsAction, view::FsView};
    use fist_types::filters::SortOrder;

    #[tokio::test]
    async fn test_global_cfg_and_init() {
        let (bind_tx, bind_rx) = tokio::sync::mpsc::unbounded_channel();
        let (render_tx, render_rx) =
            tokio::sync::mpsc::unbounded_channel::<matchmaker::message::RenderCommand<FsAction>>();
        let (watcher_tx, watcher_rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = (&bind_rx, &render_rx, &watcher_rx);

        let pool = Pool {
            pool: sqlx::SqlitePool::connect_lazy("sqlite::memory:").unwrap(),
            lambda: None,
            exclude: None,
        };
        let view = FsView::Nav {
            cwd: crate::abspath::AbsPath::new("/tmp"),
            sort: SortOrder::default(),
            vis: fist_types::filters::Visibility::default(),
            input: (String::new(), 0),
            complete: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            depth: 0,
        };

        GLOBAL::init(
            GlobalConfig::default(),
            render_tx,
            watcher_tx,
            pool,
            view,
            bind_tx,
        );
        // std::mem::forget((bind_rx, render_rx, watcher_rx));

        let cfg: &'static GlobalConfig = GLOBAL::cfg();
        assert_eq!(
            cfg.interface.alt_accept,
            GlobalConfig::default().interface.alt_accept
        );
    }
}
