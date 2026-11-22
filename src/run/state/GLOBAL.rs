#![expect(non_snake_case)]
//! Process-global singleton state: the config, database pool, and the event
//! senders used to talk to the renderer, the watcher, and the bind layer.

use std::cell::OnceCell;
use std::sync::OnceLock;

use cba::bait::ResultExt;
use log::debug;
use matchmaker::{
    action::Action,
    event::{BindSender, RenderSender},
    message::BindDirective,
};

use crate::{
    config::GlobalConfig,
    db::{DbTable, Pool},
    errors::DbError,
    run::{FsAction, item::EntryKind, pane::FsPane},
    watcher::{WatcherMessage, WatcherSender},
};
use fist_types::filters::SortOrder;

use super::{DB_FILTER, STACK};

thread_local! {
    static CONFIG: OnceCell<GlobalConfig> = const { OnceCell::new() };
    static BIND_TX: OnceCell<BindSender<FsAction>> = const { OnceCell::new() };
}

fn tls_ref<T>(value: &T) -> &'static T {
    // These values are only accessed on the thread that owns their TLS.
    unsafe { &*(value as *const T) }
}

static DB: OnceLock<Pool> = OnceLock::new();
static RENDER_TX: OnceLock<RenderSender<FsAction>> = OnceLock::new();
static WATCHER_TX: OnceLock<WatcherSender> = OnceLock::new();

/// All global functions can be called iff [`init`] has been called.
/// [`DB_FILTER`] needs to be initialized separately.
pub fn init(
    config: GlobalConfig,
    render_tx: RenderSender<FsAction>,
    watcher_tx: WatcherSender,
    db_pool: Pool,
    pane: FsPane,
    bind_tx: BindSender<FsAction>,
) {
    #[cfg(test)]
    {
        if CONFIG.with(|c| c.get().is_some()) {
            return;
        }
    }

    let sort = pane.sort_order();
    debug!("Initial sort: {sort}");

    let _ = crate::run::queue::pump::PUMP_CONFIG.set(crate::run::queue::pump::PumpConfig {
        bump_dests: config.interface.bump_transfer_destinations,
    });
    CONFIG.with(|c| c.set(config).ok());
    let _ = DB.set(db_pool);
    let _ = RENDER_TX.set(render_tx);
    let _ = WATCHER_TX.set(watcher_tx);
    let _ = BIND_TX.with(|tx| tx.set(bind_tx));
    STACK::init(pane);
}

/// This lifetime should be 'thread, but there is no such lifetime. Do not pass off thread!
pub fn cfg() -> &'static GlobalConfig {
    CONFIG
        .with(tls_ref)
        .get()
        .expect("GlobalConfig not initialized")
}

/// `#[cfg(test)]` helper: wire the render/watcher/bind senders to dummy
/// channels so tests that emit actions/toasts don't trip the
/// expect-based senders.
#[cfg(test)]
pub fn init_test_senders() {
    CONFIG.with(|c| {
        if c.get().is_none() {
            let _ = c.set(GlobalConfig::default());
        }
    });
    let (bind_tx, _bind_rx) = tokio::sync::mpsc::unbounded_channel();
    let (render_tx, _render_rx) =
        tokio::sync::mpsc::unbounded_channel::<matchmaker::message::RenderCommand<FsAction>>();
    let (watcher_tx, _watcher_rx) = tokio::sync::mpsc::unbounded_channel();

    let _ = RENDER_TX.set(render_tx);
    let _ = WATCHER_TX.set(watcher_tx);
    let _ = BIND_TX.with(|tx| tx.set(bind_tx));
}

// ------------ SENDERS --------------
pub fn send_action(action: impl Into<Action<FsAction>>) {
    if let Some(tx) = RENDER_TX.get() {
        tx.send(matchmaker::message::RenderCommand::Action(action.into()))
            ._elog();
    }
}

pub fn send_mm(msg: matchmaker::message::RenderCommand<FsAction>) {
    if let Some(tx) = RENDER_TX.get() {
        tx.send(msg)._elog();
    }
}

pub fn send_watcher(msg: WatcherMessage) {
    WATCHER_TX
        .get()
        .expect("watcher tx missing")
        .send(msg)
        ._elog();
}

pub fn send_bind(msg: BindDirective<FsAction>) {
    BIND_TX.with(|tx| {
        tx.get().expect("bind tx missing").send(msg)._elog();
    });
}

// ------------ DB ---------------------------
pub fn db() -> &'static Pool {
    DB.get().expect("GLOBAL::init not called")
}

/// Table rows for a db-backed pane, handed to `on_entry` along with their
/// SQL rank (`0..`) and probed [`EntryKind`] as the existence filter runs.
/// Local entries stream first while non-local mounts probe asynchronously.
/// The SQLite connection is released before any filesystem probe runs, and the
/// scan stops as soon as the pane's injector is closed or `on_entry` says so.
/// Returns the number of rows `on_entry` accepted.
pub async fn stream_db_entries(
    table: DbTable,
    sort: SortOrder,
    injector: &crate::run::start::FsInjector,
    on_entry: impl FnMut(usize, crate::db::Entry, EntryKind) -> bool + Send + 'static,
) -> Result<usize, DbError> {
    let config = DB_FILTER.get().expect("DB_FILTER not initialized").clone();
    let entries = {
        let mut conn = db().get_conn(table).await.elog()?;
        conn.entries_to_filter(sort, &config).await?
    };
    let inj = injector.clone();
    Ok(tokio::task::spawn_blocking(move || {
        crate::utils::probe::filter_entries_while(
            entries,
            &config,
            table,
            move || inj.is_closed(),
            on_entry,
        )
    })
    .await
    .expect("blocking entry filter failed"))
}
