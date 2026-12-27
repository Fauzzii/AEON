use std::collections::BTreeMap;

use aeon_conflict::{ConflictDecision, ConflictPolicy, evaluate_mutation};
use aeon_core::{OperationEnvelope, ProjectId};
use aeon_protocol::{
    ErrorCode, OperationOutcome, PROTOCOL_VERSION_V0_1, PushRequest, PushResponse,
};
use axum::Extension;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use sqlx::types::Json as SqlxJson;
use tokio::sync::broadcast;

use crate::AppState;
use crate::auth::{ApiError, AuthenticatedProject, sha256_hex};
use crate::ws::ChangeHint;

pub async fn push_handler(
    State(state): State<AppState>,
    auth: AuthenticatedProject,
    Extension(notifier): Extension<broadcast::Sender<ChangeHint>>,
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
        if let OperationOutcome::Accepted {
            server_sequence, ..
        } = &outcome
        {
            let _ = notifier.send(ChangeHint {
                project_id: auth.project_id.to_string(),
                server_sequence: *server_sequence,
            });
        }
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

    // Serialize writes per project so concurrent creates cannot overwrite each other
    // and BIGSERIAL change_log sequences commit in strictly monotonic order.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(auth_project_id.as_str())
        .execute(&mut *tx)
        .await?;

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

    let current_ref = current
        .as_ref()
        .map(|(ver, SqlxJson(data), is_deleted)| (*ver as u64, data, *is_deleted));

    let (result_version, change_payload) = match evaluate_mutation(
        ConflictPolicy::RejectStale,
        current_ref,
        op.base_version,
        &op.mutation,
    ) {
        ConflictDecision::Conflict { current_version } => {
            let (server_data, server_deleted) = current
                .as_ref()
                .map(|(_, SqlxJson(data), is_deleted)| (data.clone(), *is_deleted))
                .unwrap_or_else(|| (json!({}), false));
            let client_mutation = serde_json::to_value(&op.mutation).unwrap_or(Value::Null);
            let outcome = OperationOutcome::Conflict {
                operation_id: op.operation_id,
                code: ErrorCode::StaleBaseVersion,
                current_version,
                server_data: current.as_ref().map(|(_, SqlxJson(data), _)| data.clone()),
                server_deleted,
            };

            sqlx::query(
                "INSERT INTO conflict_events (
                    project_id, device_id, operation_id, collection, record_id,
                    base_version, server_version, client_mutation, server_data
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(auth_project_id.as_str())
            .bind(op.device_id.as_str())
            .bind(&op_id_str)
            .bind(op.collection.as_str())
            .bind(op.record_id.as_str())
            .bind(op.base_version as i64)
            .bind(current_version as i64)
            .bind(SqlxJson(&client_mutation))
            .bind(SqlxJson(&server_data))
            .execute(&mut *tx)
            .await?;

            // Persist conflict outcome for idempotency so retries do not duplicate conflict_events.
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
            return Ok(outcome);
        }
        ConflictDecision::NotFound => {
            tx.rollback().await?;
            return Ok(OperationOutcome::Rejected {
                operation_id: op.operation_id,
                code: ErrorCode::ValidationFailed,
                retryable: false,
            });
        }
        ConflictDecision::Apply {
            next_version,
            merged_data: Some(data),
        } => {
            sqlx::query(
                "INSERT INTO server_records (project_id, collection, record_id, version, data, deleted_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, NULL, NOW())
                ON CONFLICT (project_id, collection, record_id)
                DO UPDATE SET version = EXCLUDED.version, data = EXCLUDED.data, deleted_at = NULL, updated_at = NOW()",
            )
            .bind(auth_project_id.as_str())
            .bind(op.collection.as_str())
            .bind(op.record_id.as_str())
            .bind(next_version as i64)
            .bind(SqlxJson(&data))
            .execute(&mut *tx)
            .await?;
            (next_version, data)
        }
        ConflictDecision::Apply {
            next_version,
            merged_data: None,
        } => {
            sqlx::query(
                "UPDATE server_records
                SET version = $4, deleted_at = NOW(), updated_at = NOW()
                WHERE project_id = $1 AND collection = $2 AND record_id = $3",
            )
            .bind(auth_project_id.as_str())
            .bind(op.collection.as_str())
            .bind(op.record_id.as_str())
            .bind(next_version as i64)
            .execute(&mut *tx)
            .await?;
            (next_version, json!({ "_deleted": true }))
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
