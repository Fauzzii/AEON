use std::path::Path;
use std::time::Duration;

use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

use crate::error::StorageError;

#[derive(Debug, Clone)]
pub struct LocalStore {
    pool: SqlitePool,
}

impl LocalStore {
    /// Opens (or creates) a local SQLite database with strict durability settings and runs embedded schema migrations.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(Duration::from_secs(5));

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;

        sqlx::migrate!("./migrations/sqlite").run(&pool).await?;

        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub async fn close(self) {
        self.pool.close().await;
    }
}

#[cfg(test)]
mod tests {
    use tempfile::NamedTempFile;

    use super::*;

    #[tokio::test]
    async fn opens_with_wal_and_creates_initial_tables() {
        let tmp = NamedTempFile::new().expect("create temp db file");
        let store = LocalStore::open(tmp.path())
            .await
            .expect("open local store");

        let mode: (String,) = sqlx::query_as("PRAGMA journal_mode;")
            .fetch_one(store.pool())
            .await
            .expect("query journal_mode");
        assert_eq!(mode.0.to_lowercase(), "wal");

        let table_count: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('local_records', 'outbox_operations', 'sync_state');",
        )
        .fetch_one(store.pool())
        .await
        .expect("query tables");
        assert_eq!(table_count.0, 3);

        store.close().await;
    }
}
