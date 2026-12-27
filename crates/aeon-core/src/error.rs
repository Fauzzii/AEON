use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CoreError {
    #[error("{0} must not be empty")]
    EmptyIdentifier(&'static str),

    #[error("schema version must be greater than zero, got {0}")]
    InvalidSchemaVersion(u32),

    #[error("invalid operation status transition from {from} to {to}")]
    InvalidStatusTransition {
        from: &'static str,
        to: &'static str,
    },
}
