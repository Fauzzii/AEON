use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use mnemosyne_core::{Mutation, OperationEnvelope, ProjectId};
use mnemosyne_protocol::{
    ErrorCode, OperationOutcome, PROTOCOL_VERSION_V0_1, PushRequest, PushResponse,
};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use sqlx::types::Json as SqlxJson;

use crate::AppState;
use crate::auth::{ApiError, AuthenticatedProject, sha256_hex};

pub async fn push_handler(
    State(state): State<AppState>,
    auth: AuthenticatedProject,
    Json(req): Json<PushRequest>,
) -> Result<Json<PushResponse>, (StatusCode, Json<ApiError>)> {
    if let Err(err) = req.validate() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ApiError {
                code: ErrorCode::ValidationFailed,
                message: err.to_string(),
            }),
        ));
    }

    let mut outcomes = Vec::with_capacity(req.operations.len());
    for op in &req.operations {
        let outcome = process_single_operation(&state.pool, &auth.project_id, op)
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(ApiError {
                        code: ErrorCode::TemporaryUnavailable,
                        message: "failed to process operation".to_owned(),
                    }),
                )
            })?;
        outcomes.push(outcome);
    }

    Ok(Json(PushResponse {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        outcomes,
    }))
}

async fn process_single_operation(
    pool: &PgPool,
    auth_project_id: &ProjectId,
    op: &OperationEnvelope,
) -> Result<OperationOutcome, sqlx::Error> {
    if &op.project_id != auth_project_id {
        return Ok(OperationOutcome::Rejected {
            operation_id: op.operation_id,
            code: ErrorCode::Forbidden,
            retryable: false,
        });
    }

    if op.validate().is_err() {
        return Ok(OperationOutcome::Rejected {
            operation_id: op.operation_id,
            code: ErrorCode::ValidationFailed,
            retryable: false,
        });
    }

    let payload_hash = canonical_payload_hash(op);
    let op_id_str = op.operation_id.to_string();

    let mut tx = pool.begin().await?;

    // Ensure device row exists within this project scope
    sqlx::query(
        "INSERT INTO devices (project_id, device_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(auth_project_id.as_str())
    .bind(op.device_id.as_str())
    .execute(&mut *tx)
    .await?;

    // 1. Idempotency check
    let existing_op: Option<(String, SqlxJson<OperationOutcome>)> = sqlx::query_as(
        "SELECT payload_hash, outcome_json
         FROM processed_operations
         WHERE project_id = $1 AND operation_id = $2",
    )
    .bind(auth_project_id.as_str())
    .bind(&op_id_str)
    .fetch_optional(&mut *tx)
    .await?;

    if let Some((stored_hash, SqlxJson(stored_outcome))) = existing_op {
        tx.commit().await?;
        if stored_hash != payload_hash {
            return Ok(OperationOutcome::Rejected {
                operation_id: op.operation_id,
                code: ErrorCode::IdempotencyKeyReuse,
                retryable: false,
            });
        }
        return Ok(match stored_outcome {
            OperationOutcome::Accepted {
                operation_id,
                server_sequence,
                result_version,
            } => OperationOutcome::AlreadyAccepted {
                operation_id,
                server_sequence,
                result_version,
            },
            other => other,
        });
    }

    // 2. Lock and inspect current server record
    let current: Option<(i64, SqlxJson<Value>, bool)> = sqlx::query_as(
        "SELECT version, data, (deleted_at IS NOT NULL) AS is_deleted
         FROM server_records
         WHERE project_id = $1 AND collection = $2 AND record_id = $3
         FOR UPDATE",
    )
    .bind(auth_project_id.as_str())
    .bind(op.collection.as_str())
    .bind(op.record_id.as_str())
    .fetch_optional(&mut *tx)
    .await?;

    let (result_version, change_payload) = match &op.mutation {
        Mutation::Create { data } => {
            if let Some((ver, _, false)) = current {
                tx.rollback().await?;
                return Ok(OperationOutcome::Conflict {
                    operation_id: op.operation_id,
                    code: ErrorCode::StaleBaseVersion,
                    current_version: ver as u64,
                });
            }
            if op.base_version != 0 {
                tx.rollback().await?;
                return Ok(OperationOutcome::Conflict {
                    operation_id: op.operation_id,
                    code: ErrorCode::StaleBaseVersion,
                    current_version: 0,
                });
            }

            let next_ver: i64 = 1;
            sqlx::query(
                "INSERT INTO server_records (project_id, collection, record_id, version, data, deleted_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, NULL, NOW())
                 ON CONFLICT (project_id, collection, record_id)
                 DO UPDATE SET version = EXCLUDED.version, data = EXCLUDED.data, deleted_at = NULL, updated_at = NOW()",
            )
            .bind(auth_project_id.as_str())
            .bind(op.collection.as_str())
            .bind(op.record_id.as_str())
            .bind(next_ver)
            .bind(SqlxJson(data))
            .execute(&mut *tx)
            .await?;

            (next_ver as u64, data.clone())
        }
        Mutation::Update { patch } => {
            let Some((ver, SqlxJson(existing_data), false)) = current else {
                tx.rollback().await?;
                return Ok(OperationOutcome::Rejected {
                    operation_id: op.operation_id,
                    code: ErrorCode::ValidationFailed,
                    retryable: false,
                });
            };

            if ver as u64 != op.base_version {
                tx.rollback().await?;
                return Ok(OperationOutcome::Conflict {
                    operation_id: op.operation_id,
                    code: ErrorCode::StaleBaseVersion,
                    current_version: ver as u64,
                });
            }

            let merged = merge_json(existing_data, patch.clone());
            let next_ver = ver + 1;

            sqlx::query(
                "UPDATE server_records
                 SET version = $4, data = $5, updated_at = NOW()
                 WHERE project_id = $1 AND collection = $2 AND record_id = $3",
            )
            .bind(auth_project_id.as_str())
            .bind(op.collection.as_str())
            .bind(op.record_id.as_str())
            .bind(next_ver)
            .bind(SqlxJson(&merged))
            .execute(&mut *tx)
            .await?;

            (next_ver as u64, merged)
        }
        Mutation::Delete => {
            let Some((ver, _, false)) = current else {
                tx.rollback().await?;
                return Ok(OperationOutcome::Rejected {
                    operation_id: op.operation_id,
                    code: ErrorCode::ValidationFailed,
                    retryable: false,
                });
            };

            if ver as u64 != op.base_version {
                tx.rollback().await?;
                return Ok(OperationOutcome::Conflict {
                    operation_id: op.operation_id,
                    code: ErrorCode::StaleBaseVersion,
                    current_version: ver as u64,
                });
            }

            let next_ver = ver + 1;
            sqlx::query(
                "UPDATE server_records
                 SET version = $4, deleted_at = NOW(), updated_at = NOW()
                 WHERE project_id = $1 AND collection = $2 AND record_id = $3",
            )
            .bind(auth_project_id.as_str())
            .bind(op.collection.as_str())
            .bind(op.record_id.as_str())
            .bind(next_ver)
            .execute(&mut *tx)
            .await?;

            (next_ver as u64, json!({ "_deleted": true }))
        }
    };

    // 3. Append ordered change_log entry
    let (server_sequence,): (i64,) = sqlx::query_as(
        "INSERT INTO change_log (project_id, operation_id, collection, record_id, result_version, payload)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING server_sequence",
    )
    .bind(auth_project_id.as_str())
    .bind(&op_id_str)
    .bind(op.collection.as_str())
    .bind(op.record_id.as_str())
    .bind(result_version as i64)
    .bind(SqlxJson(&change_payload))
    .fetch_one(&mut *tx)
    .await?;

    let outcome = OperationOutcome::Accepted {
        operation_id: op.operation_id,
        server_sequence: server_sequence as u64,
        result_version,
    };

    // 4. Persist idempotency outcome atomically with the effect
    sqlx::query(
        "INSERT INTO processed_operations (project_id, operation_id, device_id, payload_hash, outcome_json)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(auth_project_id.as_str())
    .bind(&op_id_str)
    .bind(op.device_id.as_str())
    .bind(&payload_hash)
    .bind(SqlxJson(&outcome))
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(outcome)
}

fn canonical_payload_hash(op: &OperationEnvelope) -> String {
    let mutation_val = serde_json::to_value(&op.mutation).unwrap_or(Value::Null);
    let canonical = canonicalize_json(json!({
        "collection": op.collection.as_str(),
        "record_id": op.record_id.as_str(),
        "mutation": mutation_val,
        "base_version": op.base_version,
        "schema_version": op.schema_version,
    }));
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    sha256_hex(&bytes)
}

fn canonicalize_json(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map
                .into_iter()
                .map(|(k, v)| (k, canonicalize_json(v)))
                .collect();
            let mut out = Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonicalize_json).collect()),
        other => other,
    }
}

fn merge_json(base: Value, patch: Value) -> Value {
    match (base, patch) {
        (Value::Object(mut base_map), Value::Object(patch_map)) => {
            for (k, v) in patch_map {
                base_map.insert(k, v);
            }
            Value::Object(base_map)
        }
        (_, other) => other,
    }
}
