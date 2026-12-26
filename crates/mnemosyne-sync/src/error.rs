use mnemosyne_protocol::ErrorCode;
use mnemosyne_storage::StorageError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("local storage error: {0}")]
    Storage(#[from] StorageError),

    #[error("transient transport error: {0}")]
    TransientTransport(String),

    #[error("permanent transport error ({code:?}): {message}")]
    PermanentTransport {
        code: Option<ErrorCode>,
        message: String,
    },

    #[error("retries exhausted after {attempts} attempts: {last_error}")]
    RetriesExhausted { attempts: u32, last_error: String },
}
