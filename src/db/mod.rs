mod entry;
pub use entry::*;
mod connection;
pub use connection::*;
mod crud;

pub mod zoxide;

use crate::{abspath::AbsPath, errors::DbError, run::state::TASKS};
use cba::{bait::ResultExt, bath::PathExt};
use fist_types::filters::SortOrder;

use crud::MAX_PLACEHOLDERS;

pub type Epoch = i64;

impl Pool {
    /// Spawn a background task that records a directory or file visit.
    /// `folder`: `true` for dirs table, `false` for files.
    pub fn bump_path(
        &'static self,
        folder: bool,
        path: AbsPath,
    ) {
        TASKS::spawn("db bump path", async move {
            let table = if folder {
                DbTable::dirs
            } else {
                DbTable::files
            };

            match self.get_conn(table).await {
                Ok(mut conn) => {
                    if let Err(e) = conn.bump_path(path, 1).await {
                        log::error!("Error bumping entry: {}", e);
                    }
                }
                Err(e) => {
                    log::error!("Error getting connection: {}", e);
                }
            }
        });
    }

    /// Spawn a background task that sets an alias for a path, creating the entry if needed.
    pub fn set_path_alias(
        &'static self,
        path: AbsPath,
        alias: String,
        table: DbTable,
    ) {
        TASKS::spawn("db set alias", async move {
            match self.get_conn(table).await {
                Ok(mut conn) => {
                    if let Err(e) = conn.bump_path(path.clone(), 1).await {
                        log::error!("Error bumping entry: {}", e);
                        return;
                    }

                    // Update the alias
                    if let Err(e) = conn.set_alias(&path, &alias).await {
                        log::error!("Error setting alias: {}", e);
                    }
                }
                Err(e) => {
                    log::error!("Error getting connection: {}", e);
                }
            }
        });
    }
    /// Spawn a background task that moves the paths `old` and everything under
    /// it onto `new` in the tables that store filesystem paths: the dirs,
    /// files and apps history, plus the stash pane rows when `stashes` is set.
    pub fn rename_path(
        &'static self,
        old: AbsPath,
        new: AbsPath,
        stashes: bool,
    ) {
        TASKS::spawn("db rename path", async move {
            for table in [DbTable::dirs, DbTable::files, DbTable::apps] {
                match self.get_conn(table).await {
                    Ok(mut conn) => match conn.rename_path(&old, &new).await {
                        Ok(n) => log::debug!("Renamed {n} {table} entries"),
                        Err(e) => log::error!("Error renaming {table} entries: {e}"),
                    },
                    Err(e) => log::error!("Error getting connection: {e}"),
                }
            }

            if !stashes {
                return;
            }
            match self.get_conn(DbTable::stashes).await {
                Ok(mut conn) => match conn.rename_stash_paths(&old, &new).await {
                    Ok(n) => log::debug!("Renamed {n} stash entries"),
                    Err(e) => log::error!("Error renaming stash entries: {e}"),
                },
                Err(e) => log::error!("Error getting connection: {e}"),
            }
        });
    }
}

impl Connection {
    pub async fn push_files_and_folders(
        &mut self,
        paths: impl IntoIterator<Item = AbsPath>,
    ) -> Result<(), DbError> {
        // Delegate to the new function with an amount of 1
        self.bump_files_and_folders_n(paths, 1).await
    }

    pub async fn bump_files_and_folders_n(
        &mut self,
        paths: impl IntoIterator<Item = AbsPath>,
        count: i32,
    ) -> Result<(), DbError> {
        let paths: Vec<AbsPath> = paths.into_iter().collect();
        let (dirs, files) = tokio::task::spawn_blocking(move || {
            let mut dirs = Vec::new();
            let mut files = Vec::new();
            for path in paths {
                if path.is_dir() {
                    dirs.push(path);
                } else if path.is_file() {
                    files.push(path);
                }
            }
            (dirs, files)
        })
        .await
        .expect("blocking path classification failed");

        self.switch_table(DbTable::dirs);
        for f in dirs {
            self.bump_path(f, count).await?;
            // todo: maybe should also update the abspath?
        }

        self.switch_table(DbTable::files);
        for f in files {
            self.bump_path(f, count).await?;
        }

        Ok(())
    }

    /// Bump an existing entry (or insert a new one if missing).
    ///
    /// Delegates to [`Connection::bump_entry`] which branches on `use_atime`.
    /// `count` is clamped to `≥ -(entry.count)` so the count never goes negative.
    pub async fn bump_path(
        &mut self,
        path: AbsPath,
        count: i32,
    ) -> Result<(), DbError> {
        // name doesn't really do anything
        let name = path.basename();

        match self.get_entry(&path).await? {
            Some(e) => {
                let count = count.max(-(e.count.abs()));
                self.bump_entry(&e, count).await
            }
            // This variant is only called on actual paths since apps are prepopulated
            None => {
                let canonical = tokio::fs::canonicalize(path.as_path())
                    .await
                    .ok()
                    .and_then(|c| (c.as_path() != path.as_path()).then_some(c));
                let mut entry = Entry::new(name, path);
                if let Some(p) = canonical {
                    entry.cmd = p.into()
                }
                if count > 0 && self.entry_excluded(&entry) {
                    return Ok(());
                }
                self.set_entry(&entry).await
            }
        }
    }

    /// Table access for display: drops the entries rejected by
    /// `config.filter`. For [`SortOrder::none`] only, it prunes the table once
    /// the count before the filter exceeds `config.prune_max`.
    pub async fn get_entries(
        &mut self,
        sort: SortOrder,
        config: &zoxide::HistoryConfig,
        table: DbTable,
    ) -> Result<Vec<Entry>, DbError> {
        let entries = self.entries_to_filter(sort, config).await?;
        let config = config.clone();
        Ok(tokio::task::spawn_blocking(move || {
            let mut kept = Vec::with_capacity(entries.len());
            kept.extend(entries.into_iter().filter(|e| config.filter(e, table)));
            kept
        })
        .await
        .expect("blocking entry filter failed"))
    }

    /// Like [`Self::get_entries`], but hands each kept entry to `on_entry` from
    /// a blocking thread as the existence filter runs, instead of collecting
    /// them first. `on_entry` returning `false` stops the scan early.
    ///
    /// Returns the number of entries `on_entry` accepted (returned `true`
    /// for); the entry that stops the scan is not counted.
    pub async fn get_entries_while(
        &mut self,
        sort: SortOrder,
        config: &zoxide::HistoryConfig,
        table: DbTable,
        mut on_entry: impl FnMut(Entry) -> bool + Send + 'static,
    ) -> Result<usize, DbError> {
        let entries = self.entries_to_filter(sort, config).await?;
        let config = config.clone();
        Ok(tokio::task::spawn_blocking(move || {
            let mut kept = 0;
            for entry in entries {
                if !config.filter(&entry, table) {
                    continue;
                }
                if !on_entry(entry) {
                    break;
                }
                kept += 1;
            }
            kept
        })
        .await
        .expect("blocking entry filter failed"))
    }

    /// Candidate rows for [`Self::get_entries`] and
    /// [`Self::get_entries_while`], pruned down for unordered
    /// listing before any existence filtering happens.
    async fn entries_to_filter(
        &mut self,
        sort: SortOrder,
        config: &zoxide::HistoryConfig,
    ) -> Result<Vec<Entry>, DbError> {
        let mut entries = self.get_entries_range(0, 0, sort).await.elog()?;

        if matches!(sort, SortOrder::none) && entries.len() > config.prune_max {
            self.prune_tail(&entries, config.prune_max, config.prune_min)
                .await
                ._elog();
            entries.truncate(config.prune_min);
        }

        Ok(entries)
    }

    /// Prune entries beyond `prune_min` when total count exceeds `prune_max`.
    /// Requires (and is usually called when) entries are already sorted by frecency (best first).
    /// Returns the number of rows removed.
    pub async fn prune_tail(
        &mut self,
        entries: &[Entry],
        prune_max: usize,
        prune_min: usize,
    ) -> Result<u64, DbError> {
        if entries.len() > prune_max {
            let to_remove: Vec<_> = entries[prune_min..]
                .iter()
                .map(|e| e.path.clone())
                .collect();
            self.remove_entries(&to_remove).await
        } else {
            Ok(0)
        }
    }

    // remove all entries whose canonical path is contained in targets
    pub async fn remove_paths(
        &mut self,
        targets: &[AbsPath],
    ) -> Result<usize, DbError> {
        let entries: Vec<Entry> = self.get_entries_range(0, 0, SortOrder::mtime).await?;
        let targets = targets.to_vec();
        let to_delete = tokio::task::spawn_blocking(move || {
            entries
                .into_iter()
                .filter_map(|entry| {
                    let canonical = entry.path.canonicalize().ok();
                    let matched = targets.iter().any(|target| {
                        canonical
                            .as_ref()
                            .map(|p| p == target.as_path())
                            .unwrap_or(entry.path == *target)
                    });
                    matched.then_some(entry.path)
                })
                .collect::<Vec<_>>()
        })
        .await
        .expect("blocking remove_paths filter failed");

        let mut removed = 0;
        for path in to_delete {
            self.delete_entry(&path).await?;
            removed += 1;
        }

        Ok(removed)
    }
}

// ----------------------------------------------------------------
// stashes table — backing store of the [`crate::run::FsPane::Stash`] pane
// ----------------------------------------------------------------

impl Connection {
    pub async fn add_stash_entry(
        &mut self,
        name: &str,
        path: &AbsPath,
    ) -> Result<(), DbError> {
        let now = jiff::Timestamp::now().as_second();
        sqlx::query("INSERT INTO stashes (name, stash, add_time) VALUES (?, ?, ?)")
            .bind(name)
            .bind(path)
            .bind(now)
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }

    /// All entries of the named stash, ordered by add time (the injection
    /// order); the pane applies its sort nucleo-side.
    pub async fn get_stash_entries(
        &mut self,
        name: &str,
    ) -> Result<Vec<StashEntry>, DbError> {
        let sql = "SELECT * FROM stashes WHERE name = ? ORDER BY add_time DESC".to_string();
        sqlx::query_as::<_, StashEntry>(sqlx::AssertSqlSafe(sql))
            .bind(name)
            .fetch_all(&mut *self.conn)
            .await
            .cast()
    }

    /// Remove the entries of the named stash whose path is contained in
    /// `paths` — used by Trash/Delete inside the stash pane, which remove
    /// from the stash instead of deleting the actual path.
    pub async fn remove_stash_entries(
        &mut self,
        name: &str,
        paths: &[AbsPath],
    ) -> Result<u64, DbError> {
        if paths.is_empty() {
            return Ok(0);
        }

        let mut total = 0;
        for chunk in paths.chunks(MAX_PLACEHOLDERS) {
            let mut query = sqlx::QueryBuilder::new("DELETE FROM stashes WHERE name = ");
            query.push_bind(name);
            query.push(" AND stash IN (");
            let mut separated = query.separated(", ");
            for path in chunk {
                separated.push_bind(path);
            }
            query.push(")");
            total += query
                .build()
                .execute(&mut *self.conn)
                .await?
                .rows_affected();
        }
        Ok(total)
    }

    /// Whether the named stash already contains an entry for `path`.
    pub async fn stash_has_entry(
        &mut self,
        name: &str,
        path: &AbsPath,
    ) -> Result<bool, DbError> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM stashes WHERE name = ? AND stash = ? LIMIT 1")
                .bind(name)
                .bind(path)
                .fetch_optional(&mut *self.conn)
                .await?;
        Ok(row.is_some())
    }

    /// Set the tail (alias analogue of the apps pane) of the entries of the
    /// named stash whose path matches.
    pub async fn set_stash_tail(
        &mut self,
        name: &str,
        path: &AbsPath,
        tail: &str,
    ) -> Result<(), DbError> {
        sqlx::query("UPDATE stashes SET tail = ? WHERE name = ? AND stash = ?")
            .bind(tail)
            .bind(name)
            .bind(path)
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn setup_stash_conn() -> Connection {
        let pool = Pool::new("sqlite::memory:", None).await.unwrap();
        pool.get_conn(DbTable::stashes).await.unwrap()
    }

    #[tokio::test]
    async fn test_stash_has_entry_and_remove() {
        let mut conn = setup_stash_conn().await;
        let name = "test-stash";
        let a = AbsPath::new("/stash/a");
        let b = AbsPath::new("/stash/b");

        assert!(!conn.stash_has_entry(name, &a).await.unwrap());
        conn.add_stash_entry(name, &a).await.unwrap();
        assert!(conn.stash_has_entry(name, &a).await.unwrap());
        assert!(!conn.stash_has_entry(name, &b).await.unwrap());

        let removed = conn
            .remove_stash_entries(name, std::slice::from_ref(&a))
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert!(!conn.stash_has_entry(name, &a).await.unwrap());
    }
}
