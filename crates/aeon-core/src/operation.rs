use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::CoreError;
use crate::ids::{CollectionName, DeviceId, OperationId, ProjectId, RecordId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Mutation {
    Create { data: Value },
    Update { patch: Value },
    Delete,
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
