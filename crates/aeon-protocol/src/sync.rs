use aeon_core::{CollectionName, OperationEnvelope, OperationId, RecordId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{ErrorCode, ProtocolError};

pub const PROTOCOL_VERSION_V0_1: &str = "0.1";
pub const MAX_PUSH_BATCH_SIZE: usize = 200;
pub const DEFAULT_PULL_LIMIT: u32 = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushRequest {
    pub protocol_version: String,
    pub operations: Vec<OperationEnvelope>,
}

impl PushRequest {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.protocol_version != PROTOCOL_VERSION_V0_1 {
            return Err(ProtocolError::UnsupportedVersion(
                self.protocol_version.clone(),
            ));
        }
        if self.operations.is_empty() {
            return Err(ProtocolError::EmptyBatch);
        }
        if self.operations.len() > MAX_PUSH_BATCH_SIZE {
            return Err(ProtocolError::BatchTooLarge {
                max: MAX_PUSH_BATCH_SIZE,
                got: self.operations.len(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OperationOutcome {
    Accepted {
        operation_id: OperationId,
        server_sequence: u64,
        result_version: u64,
    },
    AlreadyAccepted {
        operation_id: OperationId,
        server_sequence: u64,
        result_version: u64,
    },
    Conflict {
        operation_id: OperationId,
        code: ErrorCode,
        current_version: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_data: Option<Value>,
        #[serde(default)]
        server_deleted: bool,
    },
    Rejected {
        operation_id: OperationId,
        code: ErrorCode,
        retryable: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushResponse {
    pub protocol_version: String,
    pub outcomes: Vec<OperationOutcome>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub change_id: String,
    pub server_sequence: u64,
    pub collection: CollectionName,
    pub record_id: RecordId,
    pub result_version: u64,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PullResponse {
    pub protocol_version: String,
    pub changes: Vec<ChangeRecord>,
    pub next_cursor: String,
    pub has_more: bool,
}

#[cfg(test)]
mod tests {
    use aeon_core::{DeviceId, Mutation, ProjectId};
    use chrono::Utc;
    use serde_json::json;

    use super::*;

    fn sample_operation() -> OperationEnvelope {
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
    fn push_request_validates_version_and_batch_size() {
        let ok_req = PushRequest {
            protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
            operations: vec![sample_operation()],
        };
        assert_eq!(ok_req.validate(), Ok(()));

        let bad_ver = PushRequest {
            protocol_version: "9.9".to_owned(),
            operations: vec![sample_operation()],
        };
        assert_eq!(
            bad_ver.validate(),
            Err(ProtocolError::UnsupportedVersion("9.9".to_owned()))
        );

        let empty = PushRequest {
            protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
            operations: vec![],
        };
        assert_eq!(empty.validate(), Err(ProtocolError::EmptyBatch));
    }

    #[test]
    fn push_response_outcomes_roundtrip_json() {
        let response = PushResponse {
            protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
            outcomes: vec![
                OperationOutcome::Accepted {
                    operation_id: OperationId::new(),
                    server_sequence: 105,
                    result_version: 9,
                },
                OperationOutcome::AlreadyAccepted {
                    operation_id: OperationId::new(),
                    server_sequence: 105,
                    result_version: 9,
                },
                OperationOutcome::Conflict {
                    operation_id: OperationId::new(),
                    code: ErrorCode::StaleBaseVersion,
                    current_version: 12,
                    server_data: None,
                    server_deleted: false,
                },
                OperationOutcome::Rejected {
                    operation_id: OperationId::new(),
                    code: ErrorCode::ValidationFailed,
                    retryable: false,
                },
            ],
        };

        let json = serde_json::to_string(&response).expect("serialize push response");
        assert!(json.contains("\"status\":\"conflict\""));
        assert!(json.contains("\"code\":\"STALE_BASE_VERSION\""));

        let parsed: PushResponse = serde_json::from_str(&json).expect("deserialize push response");
        assert_eq!(response, parsed);
    }

    #[test]
    fn pull_response_roundtrips_json() {
        let pull = PullResponse {
            protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
            changes: vec![ChangeRecord {
                change_id: "change_105".to_owned(),
                server_sequence: 105,
                collection: CollectionName::new("inventory_items").expect("valid collection"),
                record_id: RecordId::new("item_789").expect("valid record id"),
                result_version: 9,
                payload: json!({ "quantity": 15 }),
            }],
            next_cursor: "opaque_cursor_v1".to_owned(),
            has_more: false,
        };

        let json = serde_json::to_string(&pull).expect("serialize pull response");
        let parsed: PullResponse = serde_json::from_str(&json).expect("deserialize pull response");
        assert_eq!(pull, parsed);
    }

    #[test]
    fn error_code_retryable_classification() {
        assert!(ErrorCode::RateLimited.is_retryable());
        assert!(ErrorCode::TemporaryUnavailable.is_retryable());
        assert!(!ErrorCode::StaleBaseVersion.is_retryable());
        assert!(!ErrorCode::IdempotencyKeyReuse.is_retryable());
        assert!(!ErrorCode::ValidationFailed.is_retryable());
    }
}
