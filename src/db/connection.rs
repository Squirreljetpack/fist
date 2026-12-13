use crate::errors::DbError;
use sqlx::{
    Sqlite, SqlitePool,
    pool::PoolConnection,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};

/// Database connection pool.
///
///
///
#[derive(Clone, Debug)]
pub struct Pool {
    pub pool: SqlitePool,
    /// EMS decay constant. `None` for wall-clock atime mode, `Some(λ)` for EMS tick scoring.
    pub lambda: Option<f64>,
    pub exclude: Option<std::sync::Arc<globset::GlobSet>>,
}

pub struct Connection {
    pub conn: PoolConnection<Sqlite>,
    /// Which DB table this connection is scoped to (programs/files/dirs).
    pub table: DbTable,
    /// EMS decay constant. `None` for wall-clock atime mode, `Some(λ)` for EMS tick scoring.
    pub lambda: Option<f64>,
    pub exclude: Option<std::sync::Arc<globset::GlobSet>>,
}

#[allow(non_camel_case_types)]
#[derive(Debug, Copy, Clone, clap::ValueEnum, strum::Display)]
#[strum(serialize_all = "lowercase")]
pub enum DbTable {
    programs,
    files,
    dirs,
    stashes,
}

impl Pool {
    pub async fn new_from_cfg(cfg: &crate::config::Config) -> Result<Self, DbError> {
        let path = cfg.db_path();
        let existed = path.exists();
        let mut excludes = cfg.history.exclude.clone();
        excludes.extend(super::zoxide::tmp_excludes());
        let pool = Pool::new(&path, cfg.history.lambda)
            .await?
            .with_exclude(super::zoxide::compile_exclude(&excludes));

        // Seed default directories only if this is a fresh database
        if !existed {
            pool.seed_default_dirs(5).await?;
        }

        Ok(pool)
    }

    pub fn with_exclude(
        mut self,
        exclude: Option<std::sync::Arc<globset::GlobSet>>,
    ) -> Self {
        self.exclude = exclude;
        self
    }

    /// Seed the database with default system directories.
    ///
    /// `initial_count` is the visit count assigned to each seeded directory.
    pub async fn seed_default_dirs(
        &self,
        initial_count: i32,
    ) -> Result<(), DbError> {
        let default_dirs = crate::utils::path::default_directories();
        if default_dirs.is_empty() {
            return Ok(());
        }

        let mut conn = self.get_conn(DbTable::dirs).await?;
        for dir in default_dirs {
            if !dir.exists() {
                continue;
            }
            conn.bump_path(dir, initial_count).await?;
        }

        log::debug!("Seeded database with {} default directories", initial_count);
        Ok(())
    }

    /// Open (or create) the SQLite database at `path`, initialising tables on first use.
    ///
    /// `lambda`: `None` for wall-clock scoring, `Some(λ)` for EMS tick scoring (e.g. `Some(8e-3)`).
    pub async fn new(
        path: impl AsRef<std::path::Path>,
        lambda: Option<f64>,
    ) -> Result<Self, DbError> {
        // get url
        let path = path.as_ref();
        #[cfg(not(test))] // in-memory
        {
            if !path.exists() {
                use cba::bog::BogOkExt;
                std::fs::File::create(path)._wbog();
            }
        }

        let Some(url) = path.to_str().map(|s| format!("sqlite:{}", s)) else {
            return Err(DbError::InvalidPath(path.to_path_buf()));
        };

        log::debug!("db url: {url}");
        let options: SqliteConnectOptions = url.parse()?;
        let pool = SqlitePoolOptions::new().connect_with(options).await?;

        let ret = Self {
            pool,
            lambda,
            exclude: None,
        };
        ret.init_tables().await?;
        Ok(ret)
    }

    async fn init_tables(&self) -> Result<(), DbError> {
        let mut conn = self.get_conn(DbTable::programs).await?;

        for table in [DbTable::programs, DbTable::dirs, DbTable::files] {
            conn.switch_table(table);

            let mut query = sqlx::QueryBuilder::new("CREATE TABLE IF NOT EXISTS ");
            query.push(table.to_string());
            query.push(
                " (
                name TEXT NOT NULL,
                path BLOB PRIMARY KEY NOT NULL,
                alias TEXT NOT NULL DEFAULT '',
                cmd TEXT NOT NULL DEFAULT '',
                atime INTEGER NOT NULL,
                count INTEGER NOT NULL DEFAULT 0,
                score REAL NOT NULL DEFAULT 1.0
            )",
            );
            query.build().execute(&mut *conn.conn).await?;
        }

        // Legacy table of the pre-`programs` naming; rows are not migrated.
        sqlx::query("DROP TABLE IF EXISTS apps")
            .execute(&mut *conn.conn)
            .await?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS stashes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                stash BLOB NOT NULL,
                tail TEXT NOT NULL DEFAULT '',
                add_time INTEGER NOT NULL
            )",
        )
        .execute(&mut *conn.conn)
        .await?;

        Ok(())
    }

    pub async fn get_conn(
        &self,
        table: DbTable,
    ) -> Result<Connection, DbError> {
        let conn = self.pool.acquire().await?;
        let ret = Connection {
            conn,
            table,
            lambda: self.lambda,
            exclude: self.exclude.clone(),
        };

        log::trace!("db connected");
        Ok(ret)
    }
}

impl Connection {
    /// Does `path` match the compiled exclude matcher?
    pub fn is_excluded(
        &self,
        path: &std::path::Path,
    ) -> bool {
        super::zoxide::is_excluded(self.exclude.as_deref(), path)
    }

    /// Is this entry excluded?
    pub fn entry_excluded(
        &self,
        entry: &super::Entry,
    ) -> bool {
        super::zoxide::entry_excluded(self.exclude.as_deref(), entry)
    }
}
