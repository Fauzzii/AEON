use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    Unauthenticated,
    Forbidden,
    ValidationFailed,
    SchemaMismatch,
    StaleBaseVersion,
    IdempotencyKeyReuse,
    RateLimited,
    TemporaryUnavailable,
    CursorExpired,
}

impl ErrorCode {
    pub fn is_retryable(self) -> bool {
        matches!(self, Self::RateLimited | Self::TemporaryUnavailable)
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(String),

    #[error("push batch must contain at least one operation")]
    EmptyBatch,

    #[error("push batch exceeds maximum size of {max} operations (got {got})")]
    BatchTooLarge { max: usize, got: usize },
}
