use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("migration error: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("core validation error: {0}")]
    Core(#[from] mnemosyne_core::CoreError),

    #[error("record not found: {collection}/{record_id}")]
    RecordNotFound {
        collection: String,
        record_id: String,
    },

    #[error("record already exists: {collection}/{record_id}")]
    RecordAlreadyExists {
        collection: String,
        record_id: String,
    },

    #[error("corrupt stored data: {0}")]
    CorruptData(String),
}
