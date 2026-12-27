use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::CoreError;
use crate::ids::{CollectionName, DeviceId, OperationId, ProjectId, RecordId};

/// Reserved top-level key used by the change feed to mark soft deletes.
pub const RESERVED_DELETED_KEY: &str = "_deleted";
/// Maximum serialized byte size for a single mutation payload (safely under Axum's 2 MB body limit).
pub const MAX_MUTATION_BYTES: usize = 1_500_000;

fn contains_nul(value: &Value) -> bool {
    match value {
        Value::String(s) => s.contains('\0'),
        Value::Array(items) => items.iter().any(contains_nul),
        Value::Object(map) => map.iter().any(|(k, v)| k.contains('\0') || contains_nul(v)),
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Mutation {
    Create { data: Value },
    Update { patch: Value },
    Delete,
}

impl Mutation {
    /// Validates payload shape: `data` / `patch` must be JSON objects, must not use the
    /// reserved `_deleted` key, must not contain NUL bytes (rejected by PostgreSQL JSONB),
    /// and must fit within `MAX_MUTATION_BYTES`.
    pub fn validate(&self) -> Result<(), CoreError> {
        let body = match self {
            Self::Create { data } => data,
            Self::Update { patch } => patch,
            Self::Delete => return Ok(()),
        };
        let Some(map) = body.as_object() else {
            return Err(CoreError::InvalidMutation(
                "data/patch must be a JSON object",
            ));
        };
        if map.contains_key(RESERVED_DELETED_KEY) {
            return Err(CoreError::InvalidMutation(
                "the top-level key `_deleted` is reserved",
            ));
        }
        if contains_nul(body) {
            return Err(CoreError::InvalidMutation(
                "NUL character (\\u0000) is not supported",
            ));
        }
        if serde_json::to_vec(body).map(|b| b.len()).unwrap_or(0) > MAX_MUTATION_BYTES {
            return Err(CoreError::InvalidMutation(
                "mutation payload exceeds 1.5 MB limit",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Local,
    Pending,
    InFlight,
    Synced,
    Conflict,
    Rejected,
    Retrying,
}

impl OperationStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Pending => "pending",
            Self::InFlight => "in_flight",
            Self::Synced => "synced",
            Self::Conflict => "conflict",
            Self::Rejected => "rejected",
            Self::Retrying => "retrying",
        }
    }

    pub fn transition_to(self, next: Self) -> Result<Self, CoreError> {
        let allowed = matches!(
            (self, next),
            (Self::Local, Self::Pending)
                | (Self::Pending, Self::InFlight)
                | (
                    Self::InFlight,
                    Self::Synced | Self::Conflict | Self::Rejected | Self::Retrying
                )
                | (Self::Retrying, Self::InFlight | Self::Rejected)
        );

        if allowed {
            Ok(next)
        } else {
            Err(CoreError::InvalidStatusTransition {
                from: self.as_str(),
                to: next.as_str(),
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperationEnvelope {
    pub operation_id: OperationId,
    pub project_id: ProjectId,
    pub device_id: DeviceId,
    pub client_sequence: u64,
    pub collection: CollectionName,
    pub record_id: RecordId,
    pub mutation: Mutation,
    pub base_version: u64,
    pub schema_version: u32,
    pub created_at: DateTime<Utc>,
}

impl OperationEnvelope {
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.schema_version == 0 {
            return Err(CoreError::InvalidSchemaVersion(self.schema_version));
        }
        self.mutation.validate()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample_envelope() -> OperationEnvelope {
        OperationEnvelope {
            operation_id: OperationId::new(),
            project_id: ProjectId::new("project_123").expect("valid project id"),
            device_id: DeviceId::new("device_456").expect("valid device id"),
            client_sequence: 1,
            collection: CollectionName::new("inventory_items").expect("valid collection"),
            record_id: RecordId::new("item_789").expect("valid record id"),
            mutation: Mutation::Update {
                patch: json!({ "quantity": 15 }),
            },
            base_version: 8,
            schema_version: 1,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn status_allows_valid_lifecycle_and_retry_flow() {
        let s = OperationStatus::Local
            .transition_to(OperationStatus::Pending)
            .and_then(|s| s.transition_to(OperationStatus::InFlight))
            .and_then(|s| s.transition_to(OperationStatus::Retrying))
            .and_then(|s| s.transition_to(OperationStatus::InFlight))
            .and_then(|s| s.transition_to(OperationStatus::Synced));

        assert_eq!(s, Ok(OperationStatus::Synced));
    }

    #[test]
    fn mutation_validation_rejects_non_objects_and_reserved_key() {
        assert!(
            Mutation::Create {
                data: json!({ "name": "ok" })
            }
            .validate()
            .is_ok()
        );
        assert!(Mutation::Delete.validate().is_ok());
        assert!(
            Mutation::Create {
                data: json!("not an object")
            }
            .validate()
            .is_err()
        );
        assert!(
            Mutation::Update {
                patch: json!([1, 2])
            }
            .validate()
            .is_err()
        );
        assert!(
            Mutation::Create {
                data: json!({ "_deleted": true })
            }
            .validate()
            .is_err()
        );
        assert!(
            Mutation::Update {
                patch: json!({ "_deleted": false })
            }
            .validate()
            .is_err()
        );
        assert!(
            Mutation::Create {
                data: json!({ "text": "hello\0world" })
            }
            .validate()
            .is_err()
        );
        assert!(
            Mutation::Create {
                data: json!({ "bad\0key": "ok" })
            }
            .validate()
            .is_err()
        );
        assert!(
            Mutation::Create {
                data: json!({ "blob": "a".repeat(MAX_MUTATION_BYTES + 1) })
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn identifiers_reject_oversized_values() {
        let long = "x".repeat(crate::ids::MAX_IDENTIFIER_LEN + 1);
        assert_eq!(
            RecordId::new(long),
            Err(CoreError::IdentifierTooLong(
                "record_id",
                crate::ids::MAX_IDENTIFIER_LEN
            ))
        );
        assert!(RecordId::new("x".repeat(crate::ids::MAX_IDENTIFIER_LEN)).is_ok());
    }

    #[test]
    fn status_rejects_illegal_transitions() {
        assert_eq!(
            OperationStatus::Local.transition_to(OperationStatus::Synced),
            Err(CoreError::InvalidStatusTransition {
                from: "local",
                to: "synced",
            })
        );

        assert_eq!(
            OperationStatus::Synced.transition_to(OperationStatus::Pending),
            Err(CoreError::InvalidStatusTransition {
                from: "synced",
                to: "pending",
            })
        );
    }

    #[test]
    fn envelope_validates_schema_version_and_roundtrips_json() {
        let mut envelope = sample_envelope();
        assert_eq!(envelope.validate(), Ok(()));

        let json = serde_json::to_string(&envelope).expect("serialize envelope");
        assert!(json.contains("\"type\":\"update\""));

        let parsed: OperationEnvelope = serde_json::from_str(&json).expect("deserialize envelope");
        assert_eq!(envelope, parsed);

        envelope.schema_version = 0;
        assert_eq!(envelope.validate(), Err(CoreError::InvalidSchemaVersion(0)));
    }
}
