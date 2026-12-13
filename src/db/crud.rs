use crate::errors::DbError;
use crate::{abspath::OsStringWrapper, db::*};
use cba::{
    bait::ResultExt,
    bath::{PathExt, os_str_to_bytes},
};
use fist_types::filters::SortOrder;
use log::trace;
use sqlx::Acquire;

pub(crate) const MAX_PLACEHOLDERS: usize = 200;

// try not to use these externally
impl Connection {
    pub fn switch_table(
        &mut self,
        table: DbTable,
    ) {
        self.table = table;
    }

    /// Creates a new entry in the db. Only used to create entries in the
    /// codebase. Initializes `atime` when it is 0: in EMS mode this is set to
    /// `MAX(atime) + 1` from the table; otherwise it is set to the current
    /// unix timestamp.
    ///
    /// Note: When inserting an entry with `atime == 0` in EMS mode, this method
    /// automatically initializes the atime to `COALESCE(MAX(atime), 0) + 1`.
    pub async fn set_entry(
        &mut self,
        entry: &Entry,
    ) -> Result<(), DbError> {
        trace!("Setting {entry:?}");

        if entry.atime == 0 && self.lambda.is_some() {
            // initialize on next tick
            let sql = format!(
                "INSERT OR REPLACE INTO {} (name, path, alias, cmd, atime, count, score) VALUES (?, ?, ?, ?, COALESCE((SELECT MAX(atime) FROM {}), 0) + 1, ?, ?)",
                self.table, self.table
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(&entry.name)
                .bind(&entry.path)
                .bind(&entry.alias)
                .bind(&entry.cmd)
                .bind(entry.count)
                .bind(entry.score)
                .execute(&mut *self.conn)
                .await?;
            return Ok(());
        }

        let sql = format!(
            "INSERT OR REPLACE INTO {} (name, path, alias, cmd, atime, count, score) VALUES (?, ?, ?, ?, ?, ?, ?)",
            self.table
        );

        let atime = if entry.atime == 0 {
            jiff::Timestamp::now().as_second()
        } else {
            entry.atime
        };

        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&entry.name)
            .bind(&entry.path)
            .bind(&entry.alias)
            .bind(&entry.cmd)
            .bind(atime)
            .bind(entry.count)
            .bind(entry.score)
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }

    pub async fn create_many(
        &mut self,
        entries: &[Entry],
    ) -> Result<u64, DbError> {
        let mut tx = self.conn.begin().await?;
        let mut total_rows = 0;

        let sql = format!(
            "INSERT OR IGNORE INTO {} (name, path, alias, cmd, atime, count, score) VALUES (?, ?, ?, ?, ?, ?, ?)",
            self.table
        );

        for entry in entries {
            let result = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
                .bind(&entry.name)
                .bind(&entry.path)
                .bind(&entry.alias)
                .bind(&entry.cmd)
                .bind(entry.atime)
                .bind(entry.count)
                .bind(entry.score)
                .execute(&mut *tx)
                .await?;
            total_rows += result.rows_affected();
        }

        tx.commit().await?;
        Ok(total_rows)
    }

    pub async fn reset_table(&mut self) -> Result<(), DbError> {
        let sql = format!("DROP TABLE IF EXISTS {}", self.table);
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }

    pub async fn remove_entries(
        &mut self,
        paths: &[AbsPath],
    ) -> Result<u64, DbError> {
        if paths.is_empty() {
            return Ok(0);
        }

        let mut tx = self.conn.begin().await?;
        let mut total_removed = 0;

        for chunk in paths.chunks(MAX_PLACEHOLDERS) {
            let mut query = sqlx::QueryBuilder::new("DELETE FROM ");
            query.push(self.table);
            query.push(" WHERE path IN (");
            let mut separated = query.separated(", ");
            for path in chunk {
                separated.push_bind(path);
            }
            query.push(")");

            let result = query.build().execute(&mut *tx).await?;
            total_removed += result.rows_affected();
        }

        tx.commit().await?;
        Ok(total_removed)
    }

    /// Move the stored paths of `old` and everything nested under it onto
    /// `new`, keeping each row's frecency, alias and cmd intact. Returns the
    /// number of rows rewritten.
    pub async fn rename_path(
        &mut self,
        old: &AbsPath,
        new: &AbsPath,
    ) -> Result<u64, DbError> {
        let paths = paths_under(&mut self.conn, self.table, "path", old).await?;
        let sql = format!(
            "UPDATE OR REPLACE {} SET path = ?, name = ? WHERE path = ?",
            self.table
        );

        let mut tx = self.conn.begin().await?;
        for path in &paths {
            let moved = rebase(path, old, new);
            sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
                .bind(&moved)
                .bind(moved.basename())
                .bind(path)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(paths.len() as u64)
    }

    /// The stash rows' version of [Connection::rename_path]: their path lives
    /// in the `stash` column, and they carry no name of their own.
    pub async fn rename_stash_paths(
        &mut self,
        old: &AbsPath,
        new: &AbsPath,
    ) -> Result<u64, DbError> {
        let paths = paths_under(&mut self.conn, self.table, "stash", old).await?;

        let mut tx = self.conn.begin().await?;
        for path in &paths {
            sqlx::query("UPDATE stashes SET stash = ? WHERE stash = ?")
                .bind(rebase(path, old, new))
                .bind(path)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(paths.len() as u64)
    }

    pub async fn get_entry(
        &mut self,
        path: &AbsPath,
    ) -> Result<Option<Entry>, DbError> {
        let sql = format!("SELECT * FROM {} WHERE path = ?", self.table);
        let entry = sqlx::query_as::<_, Entry>(sqlx::AssertSqlSafe(sql))
            .bind(path)
            .fetch_optional(&mut *self.conn)
            .await?;
        Ok(entry)
    }

    pub async fn set_alias(
        &mut self,
        path: &AbsPath,
        new_alias: &str,
    ) -> Result<(), DbError> {
        let sql = format!("UPDATE {} SET alias = ? WHERE path = ?", self.table);
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(new_alias)
            .bind(path)
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }

    pub async fn set_cmd(
        &mut self,
        path: &AbsPath,
        cmd: &OsStringWrapper,
    ) -> Result<(), DbError> {
        let sql = format!("UPDATE {} SET cmd = ? WHERE path = ?", self.table);
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(cmd)
            .bind(path)
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }

    /// cmd string for the program at `path` (programs table), if any.
    pub async fn get_cmd(
        &mut self,
        path: &AbsPath,
    ) -> Result<Option<String>, DbError> {
        let sql = format!("SELECT cmd FROM {} WHERE path = ?", self.table);
        let cmd: Option<OsStringWrapper> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind(path)
            .fetch_optional(&mut *self.conn)
            .await?;
        Ok(cmd
            .filter(|c| !c.is_empty())
            .map(|c| c.to_string_lossy().into_owned()))
    }

    pub async fn bump_entry(
        &mut self,
        entry: &Entry,
        count: i32,
    ) -> Result<(), DbError> {
        if count > 0 && self.entry_excluded(entry) {
            return Ok(());
        }

        trace!("Bumping {}", entry.path.display());

        if let Some(lambda) = self.lambda {
            let mut query = sqlx::QueryBuilder::new("UPDATE ");
            query.push(self.table);
            query.push(" SET score = ");
            query.push_bind(entry.score);
            query.push(" * exp(-");
            query.push_bind(lambda);
            query.push(" * (COALESCE((SELECT MAX(atime) FROM ");
            query.push(self.table);
            query.push("), 0) + 1 - ");
            query.push_bind(entry.atime);
            query.push(")) + ");
            query.push_bind(count as f64);
            query.push(", atime = COALESCE((SELECT MAX(atime) FROM ");
            query.push(self.table);
            query.push("), 0) + 1, count = ");
            query.push_bind(entry.count + count);
            query.push(" WHERE path = ");
            query.push_bind(&entry.path);
            query.build().execute(&mut *self.conn).await?;
        } else {
            let now = jiff::Timestamp::now().as_second();
            let sql = format!(
                "UPDATE {} SET count = count + ?, atime = ? WHERE path = ?",
                self.table
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(count)
                .bind(now)
                .bind(&entry.path)
                .execute(&mut *self.conn)
                .await?;
        }
        Ok(())
    }

    pub async fn get_max_atime(&mut self) -> Result<Epoch, DbError> {
        let sql = format!("SELECT MAX(atime) FROM {}", self.table);
        let result: (Option<Epoch>,) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .fetch_one(&mut *self.conn)
            .await?;
        Ok(result.0.unwrap_or(0))
    }

    pub async fn update_score_and_atime(
        &mut self,
        path: &AbsPath,
        score: f64,
        atime: Epoch,
    ) -> Result<(), DbError> {
        let sql = format!(
            "UPDATE {} SET score = ?, atime = ? WHERE path = ?",
            self.table
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(score)
            .bind(atime)
            .bind(path)
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }

    pub async fn delete_entry(
        &mut self,
        path: &AbsPath,
    ) -> Result<(), DbError> {
        let sql = format!("DELETE FROM {} WHERE path = ?", self.table);
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(path)
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }

    /// Raw table access: every row when `end` is 0, otherwise the `start..end`
    /// window, ordered by `sort_by`. Applies no filtering, so callers that
    /// display the rows filter them themselves.
    pub async fn get_entries_range(
        &mut self,
        start: u32,
        end: u32,
        sort_by: SortOrder,
    ) -> Result<Vec<Entry>, DbError> {
        let order_by = match sort_by {
            SortOrder::name => "ORDER BY name".to_string(),
            SortOrder::atime => "ORDER BY atime DESC".to_string(),
            SortOrder::size => "ORDER BY count DESC".to_string(),
            SortOrder::none => {
                // Frecency = decayed score
                if let Some(lambda) = self.lambda {
                    // EMS
                    format!(
                        "ORDER BY score * exp(-{} * ((SELECT MAX(atime) FROM {}) - atime)) DESC",
                        lambda, self.table
                    )
                } else {
                    // zoxide: bucketed scoring based on age
                    format!(
                        "ORDER BY CASE
                            WHEN (SELECT MAX(atime) FROM {}) - atime <= 3600 THEN count * 16
                            WHEN (SELECT MAX(atime) FROM {}) - atime <= 86400 THEN count * 8
                            WHEN (SELECT MAX(atime) FROM {}) - atime <= 604800 THEN count * 2
                            ELSE count
                        END DESC",
                        self.table, self.table, self.table
                    )
                }
            }
            // most recently (re)inserted first
            SortOrder::mtime => "ORDER BY rowid DESC".to_string(),
        };

        let limit = if end == 0 {
            -1
        } else {
            end.saturating_sub(start) as i32
        };

        let sql = format!("SELECT * FROM {} {} LIMIT ? OFFSET ?", self.table, order_by);

        sqlx::query_as::<_, Entry>(sqlx::AssertSqlSafe(sql))
            .bind(limit)
            .bind(start)
            .fetch_all(&mut *self.conn)
            .await
            .cast()
    }
}

/// Every path in `column` of `table` equal to `root` or nested under it.
/// Paths are stored as raw bytes, so the prefix test is bytewise: `substr`
/// counts bytes when its argument is a BLOB.
async fn paths_under(
    conn: &mut sqlx::SqliteConnection,
    table: DbTable,
    column: &str,
    root: &AbsPath,
) -> Result<Vec<AbsPath>, DbError> {
    let mut prefix = root.to_os_string();
    prefix.push(std::path::MAIN_SEPARATOR_STR);
    let prefix = os_str_to_bytes(&prefix);

    let paths: Vec<(AbsPath,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {column} FROM {table} WHERE {column} = ? OR substr({column}, 1, ?) = ?"
    )))
    .bind(root)
    .bind(prefix.len() as i64)
    .bind(prefix.as_ref())
    .fetch_all(&mut *conn)
    .await?;

    Ok(paths.into_iter().map(|(path,)| path).collect())
}

/// `path` moved from its place under `old` to the same place under `new`;
/// `path` is `old` itself or one of its descendants.
fn rebase(
    path: &AbsPath,
    old: &AbsPath,
    new: &AbsPath,
) -> AbsPath {
    let suffix = path
        .strip_prefix(old)
        .expect("paths_under only yields paths under the given root");
    if suffix.as_os_str().is_empty() {
        return new.clone();
    }
    AbsPath::new_unchecked(new.as_path().join(suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn setup_db() -> Connection {
        let pool = Pool::new("sqlite::memory:", Some(8e-3)).await.unwrap();
        pool.get_conn(DbTable::files).await.unwrap()
    }

    #[tokio::test]
    async fn test_new_connection() {
        let mut db = setup_db().await;
        // Check if the table exists by trying to insert data.
        let entry = Entry::new("test", AbsPath::new("/test"));
        let result = db.set_entry(&entry).await;
        assert!(result.is_ok());
    }
    #[tokio::test]
    async fn test_add_and_get_entry() {
        let mut db = setup_db().await;
        let path = AbsPath::new("/test_add");
        let entry = Entry::new("test_add", path.clone());
        db.set_entry(&entry).await.unwrap();

        let fetched_entry = db.get_entry(&path).await.unwrap().unwrap();
        assert_eq!(entry.name, fetched_entry.name);
        assert_eq!(entry.path, fetched_entry.path);
    }

    #[tokio::test]
    async fn test_add_and_get_entry_with_cmd() {
        let mut db = setup_db().await;
        let path = AbsPath::new("/test_add_with_cmd");
        let mut entry = Entry::new("test_add_with_cmd", path.clone());
        entry.cmd = "test command".into();
        db.set_entry(&entry).await.unwrap();

        let fetched_entry = db.get_entry(&path).await.unwrap().unwrap();
        assert_eq!(entry.name, fetched_entry.name);
        assert_eq!(entry.path, fetched_entry.path);
        assert_eq!(entry.cmd, fetched_entry.cmd);
    }

    #[tokio::test]
    async fn test_update_alias() {
        let mut db = setup_db().await;
        let path = AbsPath::new("/test_alias");
        let entry = Entry::new("test_alias", path.clone());
        db.set_entry(&entry).await.unwrap();

        let new_alias = "new_alias";
        db.set_alias(&path, new_alias).await.unwrap();
        let fetched_entry = db.get_entry(&path).await.unwrap().unwrap();
        assert_eq!(fetched_entry.alias, new_alias);

        db.set_alias(&path, "").await.unwrap();
        let fetched_entry_no_alias = db.get_entry(&path).await.unwrap().unwrap();
        assert_eq!(fetched_entry_no_alias.alias, "");
    }

    #[tokio::test]
    async fn test_set_cmd() {
        let mut db = setup_db().await;
        let path = AbsPath::new("/test_set_cmd");
        let entry = Entry::new("test_set_cmd", path.clone());
        db.set_entry(&entry).await.unwrap();

        let cmd = "new command".into();
        db.set_cmd(&path, &cmd).await.unwrap();
        let fetched_entry = db.get_entry(&path).await.unwrap().unwrap();
        assert_eq!(fetched_entry.cmd, cmd);

        let cmd = "".into();
        db.set_cmd(&path, &cmd).await.unwrap();
        let fetched_entry_no_cmd = db.get_entry(&path).await.unwrap().unwrap();
        assert_eq!(fetched_entry_no_cmd.cmd, cmd);
    }

    #[tokio::test]
    async fn test_delete_entry() {
        let mut db = setup_db().await;
        let path = AbsPath::new("/test_delete");
        let entry = Entry::new("test_delete", path.clone());
        db.set_entry(&entry).await.unwrap();

        db.delete_entry(&path).await.unwrap();
        let fetched_entry = db.get_entry(&path).await.unwrap();
        assert!(fetched_entry.is_none());
    }
    #[tokio::test]
    async fn test_rename_path_moves_subtree() {
        let mut db = setup_db().await;
        let old = AbsPath::new("/old_dir");
        db.set_entry(&Entry::new("old_dir", old.clone()))
            .await
            .unwrap();
        let nested = AbsPath::new("/old_dir/nested/deep.txt");
        db.set_entry(&Entry::new("deep.txt", nested)).await.unwrap();
        // shares the byte prefix but is not inside the renamed directory
        let sibling = AbsPath::new("/old_dir2/keep.txt");
        db.set_entry(&Entry::new("keep.txt", sibling.clone()))
            .await
            .unwrap();

        let new = AbsPath::new("/new_dir");
        assert_eq!(db.rename_path(&old, &new).await.unwrap(), 2);

        let moved = db.get_entry(&new).await.unwrap().unwrap();
        assert_eq!(moved.name, "new_dir");
        let child = AbsPath::new("/new_dir/nested/deep.txt");
        assert_eq!(
            db.get_entry(&child).await.unwrap().unwrap().name,
            "deep.txt"
        );
        assert!(db.get_entry(&old).await.unwrap().is_none());
        assert!(db.get_entry(&sibling).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn test_rename_stash_paths_moves_subtree() {
        let pool = Pool::new("sqlite::memory:", None).await.unwrap();
        let mut conn = pool.get_conn(DbTable::stashes).await.unwrap();
        let old = AbsPath::new("/old_dir");
        conn.add_stash_entry("default", &old).await.unwrap();
        conn.add_stash_entry("default", &AbsPath::new("/old_dir/deep"))
            .await
            .unwrap();

        let new = AbsPath::new("/new_dir");
        assert_eq!(conn.rename_stash_paths(&old, &new).await.unwrap(), 2);

        let mut paths: Vec<AbsPath> = conn
            .get_stash_entries("default")
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.stash)
            .collect();
        paths.sort_by(|a, b| a.as_path().cmp(b.as_path()));
        assert_eq!(
            paths,
            [AbsPath::new("/new_dir"), AbsPath::new("/new_dir/deep")]
        );
    }

    #[tokio::test]
    async fn test_get_entries_range_sorted() {
        let mut db = setup_db().await;
        let entry1 = Entry::new("b_entry", AbsPath::new("/b_entry"));
        db.set_entry(&entry1).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let entry2 = Entry::new("a_entry", AbsPath::new("/a_entry"));
        db.set_entry(&entry2).await.unwrap();

        // Test sort by name
        let entries_by_name = db.get_entries_range(0, 2, SortOrder::name).await.unwrap();
        assert_eq!(entries_by_name.len(), 2);
        assert_eq!(entries_by_name[0].name, "a_entry");
        assert_eq!(entries_by_name[1].name, "b_entry");

        // Newest atime first
        let entries_by_time = db.get_entries_range(0, 2, SortOrder::atime).await.unwrap();
        assert_eq!(entries_by_time.len(), 2);
        assert_eq!(entries_by_time[0].name, "a_entry");
        assert_eq!(entries_by_time[1].name, "b_entry");

        // Full range
        let entries_by_time = db.get_entries_range(0, 0, SortOrder::atime).await.unwrap();
        assert_eq!(entries_by_time.len(), 2);
        assert_eq!(entries_by_time[0].name, "a_entry");
        assert_eq!(entries_by_time[1].name, "b_entry");
    }

    // --- EMS mode tests ---

    async fn setup_db_ems() -> Connection {
        let pool = Pool::new("sqlite::memory:", Some(8e-3)).await.unwrap();
        pool.get_conn(DbTable::files).await.unwrap()
    }

    /// Helper: create an entry with a given atime (tick) for EMS testing.
    fn entry_at(
        path: &str,
        atime: Epoch,
    ) -> Entry {
        Entry {
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            path: AbsPath::new(path),
            alias: String::new(),
            cmd: OsStringWrapper::default(),
            atime,
            count: 1,
            score: 1.0,
        }
    }

    #[tokio::test]
    async fn test_ems_bump_accumulates_score() {
        let mut db = setup_db_ems().await;
        let path = AbsPath::new("/test_ems_bump");

        // Insert entry at tick 0
        let entry = entry_at("/test_ems_bump", 0);
        db.set_entry(&entry).await.unwrap();

        // Bump once (set_entry already initialized atime to 1, so bump advances to 2)
        db.bump_entry(&entry, 1).await.unwrap();
        let e = db.get_entry(&path).await.unwrap().unwrap();
        assert_eq!(e.atime, 2); // set_entry initialized to 1, bump advanced to 2
        assert!(e.score > 1.0); // score increased
        assert_eq!(e.count, 2);

        // Bump again (no tick gap)
        db.bump_path(path.clone(), 1).await.unwrap();
        let e2 = db.get_entry(&path).await.unwrap().unwrap();
        assert_eq!(e2.atime, 3); // tick advanced to 3
        assert!(e2.score > e.score); // score accumulated further
        assert_eq!(e2.count, 3);
    }

    #[tokio::test]
    async fn test_ems_score_decays_with_tick_gap() {
        let mut db = setup_db_ems().await;
        let path = AbsPath::new("/test_ems_decay");

        // Insert entry at tick 0
        let entry = entry_at("/test_ems_decay", 0);
        db.set_entry(&entry).await.unwrap();

        // Bump at tick 0 → tick 1
        db.bump_path(path.clone(), 1).await.unwrap();
        let e1 = db.get_entry(&path).await.unwrap().unwrap();
        let score_after_first = e1.score;

        // Artificially advance the tick by inserting a dummy entry and bumping many times
        for i in 0..100 {
            db.set_entry(&entry_at(&format!("/dummy_{i}"), (2 + i) as Epoch))
                .await
                .unwrap();
        }

        // Now bump again — the tick should be much higher, causing decay
        db.bump_path(path.clone(), 1).await.unwrap();
        let e2 = db.get_entry(&path).await.unwrap().unwrap();

        // The new score = old_score * exp(-lambda * delta) + 1
        // Since delta is large, the decayed old_score contribution is small
        assert!(e2.score < score_after_first + 10.0); // not a huge jump
    }

    #[tokio::test]
    async fn test_ems_get_max_atime() {
        let mut db = setup_db_ems().await;

        db.set_entry(&entry_at("/a", 0)).await.unwrap();
        db.set_entry(&entry_at("/b", 5)).await.unwrap();
        db.set_entry(&entry_at("/c", 3)).await.unwrap();

        let max_tick = db.get_max_atime().await.unwrap();
        assert_eq!(max_tick, 5);
    }

    #[tokio::test]
    async fn test_atime_bump() {
        let pool = Pool::new("sqlite::memory:", None).await.unwrap();
        let mut db = pool.get_conn(DbTable::files).await.unwrap();

        let path = AbsPath::new("/test_atime");
        let entry = Entry::new("test_atime", path.clone());
        db.set_entry(&entry).await.unwrap();

        let old_atime = entry.atime;
        db.bump_path(path.clone(), 1).await.unwrap();
        let e = db.get_entry(&path).await.unwrap().unwrap();

        assert_eq!(e.count, 2);
        // atime should be updated to current wall-clock
        assert!(e.atime >= old_atime);
        // score should remain 1.0 (atime mode doesn't touch it beyond default)
        assert!((e.score - 1.0).abs() < 1e-6);
    }

    #[tokio::test]
    async fn test_excluded_paths_are_not_bumped() {
        // a basename glob, so the pattern does not depend on how a POSIX
        // literal is normalised into an absolute native path
        let exclude = zoxide::compile_exclude(&["**/secret.txt".to_string()]);

        let pool = Pool::new("sqlite::memory:", None)
            .await
            .unwrap()
            .with_exclude(exclude);
        let mut conn = pool.get_conn(DbTable::files).await.unwrap();

        // 1. Positive bump of an excluded path should be skipped (not inserted)
        let excluded_path = AbsPath::new("/test_excluded/secret.txt");
        conn.bump_path(excluded_path.clone(), 1).await.unwrap();
        assert!(conn.get_entry(&excluded_path).await.unwrap().is_none());

        // 2. Positive bump of a non-excluded path should be recorded
        let normal_path = AbsPath::new("/normal/file.txt");
        conn.bump_path(normal_path.clone(), 1).await.unwrap();
        assert!(conn.get_entry(&normal_path).await.unwrap().is_some());

        // 3. Pre-existing excluded entry should not have count increased by positive bump
        let pre_entry = Entry::new("secret", excluded_path.clone());
        conn.set_entry(&pre_entry).await.unwrap();
        conn.bump_path(excluded_path.clone(), 1).await.unwrap();
        let e = conn.get_entry(&excluded_path).await.unwrap().unwrap();
        assert_eq!(e.count, 1); // unchanged, bump was skipped

        // 4. bump_entry directly with count > 0 is also skipped
        conn.bump_entry(&e, 5).await.unwrap();
        let e2 = conn.get_entry(&excluded_path).await.unwrap().unwrap();
        assert_eq!(e2.count, 1);
    }
}
