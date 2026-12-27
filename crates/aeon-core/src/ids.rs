use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::CoreError;

/// Globally unique, time-ordered operation identifier (UUID v7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OperationId(Uuid);

impl OperationId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }

    pub fn from_uuid(id: Uuid) -> Self {
        Self(id)
    }

    pub fn as_uuid(&self) -> Uuid {
        self.0
    }
}

impl Default for OperationId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for OperationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Maximum identifier length. Keeps values safely under PostgreSQL btree index row limits so a
/// single oversized id can never poison a push batch.
pub const MAX_IDENTIFIER_LEN: usize = 256;

macro_rules! string_id {
    ($name:ident, $label:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, CoreError> {
                let raw = value.into();
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(CoreError::EmptyIdentifier($label));
                }
                if trimmed.contains('\0') {
                    return Err(CoreError::InvalidMutation(
                        "identifier must not contain NUL character",
                    ));
                }
                if trimmed.chars().count() > MAX_IDENTIFIER_LEN {
                    return Err(CoreError::IdentifierTooLong($label, MAX_IDENTIFIER_LEN));
                }
                Ok(Self(trimmed.to_owned()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = CoreError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

string_id!(ProjectId, "project_id");
string_id!(DeviceId, "device_id");
string_id!(CollectionName, "collection");
string_id!(RecordId, "record_id");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_id_generates_unique_v7_and_roundtrips_json() {
        let a = OperationId::new();
        let b = OperationId::new();
        assert_ne!(a, b);

        let json = serde_json::to_string(&a).expect("serialize operation id");
        let parsed: OperationId = serde_json::from_str(&json).expect("deserialize operation id");
        assert_eq!(a, parsed);
    }

    #[test]
    fn string_ids_reject_empty_and_whitespace() {
        assert_eq!(
            ProjectId::new(""),
            Err(CoreError::EmptyIdentifier("project_id"))
        );
        assert_eq!(
            DeviceId::new("   "),
            Err(CoreError::EmptyIdentifier("device_id"))
        );
    }

    #[test]
    fn string_ids_trim_and_reject_empty_on_json_deserialize() {
        let id = RecordId::new("  item_789  ").expect("valid record id");
        assert_eq!(id.as_str(), "item_789");

        let json = serde_json::to_string(&id).expect("serialize");
        assert_eq!(json, "\"item_789\"");

        let invalid: Result<RecordId, _> = serde_json::from_str("\"   \"");
        assert!(invalid.is_err());
    }
}
