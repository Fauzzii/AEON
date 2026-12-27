use std::env;

use aeon_conflict::{ConflictDecision, ConflictPolicy, evaluate_mutation};
use aeon_core::Mutation;
use aeon_protocol::ErrorCode;
use axum::extract::{Path, Query, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as SqlxJson;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::AppState;
use crate::auth::ApiError;
use crate::ws::ChangeHint;

#[derive(Debug, Serialize)]
pub struct OverviewResponse {
    pub status: &'static str,
    pub projects: i64,
    pub devices: i64,
    pub records: i64,
    pub changes: i64,
    pub processed_operations: i64,
    pub open_conflicts: i64,
}

#[derive(Debug, Serialize)]
pub struct ProjectSummary {
    pub project_id: String,
    pub name: String,
    pub created_at: String,
    pub device_count: i64,
    pub record_count: i64,
}

#[derive(Debug, Serialize)]
pub struct AdminChangeItem {
    pub server_sequence: i64,
    pub project_id: String,
    pub operation_id: String,
    pub collection: String,
    pub record_id: String,
    pub result_version: i64,
    pub payload: Value,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct AdminConflictItem {
    pub conflict_id: i64,
    pub project_id: String,
    pub device_id: String,
    pub operation_id: String,
    pub collection: String,
    pub record_id: String,
    pub base_version: i64,
    pub server_version: i64,
    pub client_mutation: Value,
    pub server_data: Value,
    pub status: String,
    pub resolution: Option<String>,
    pub created_at: String,
    pub resolved_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ChangesQuery {
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct ConflictsQuery {
    pub status: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolutionStrategy {
    KeepServer,
    ForceClient,
}

#[derive(Debug, Deserialize)]
pub struct ResolveConflictRequest {
    pub strategy: ConflictResolutionStrategy,
}

#[derive(Debug, Serialize)]
pub struct ResolveConflictResponse {
    pub conflict_id: i64,
    pub status: &'static str,
    pub resolution: &'static str,
    pub result_version: Option<u64>,
    pub server_sequence: Option<u64>,
}

fn verify_admin_token(headers: &HeaderMap) -> Result<(), (StatusCode, Json<ApiError>)> {
    let expected = env::var("ADMIN_TOKEN").unwrap_or_default();
    let expected = expected.trim();
    if expected.is_empty() {
        let allow_insecure = env::var("ALLOW_INSECURE_ADMIN")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        if allow_insecure {
            return Ok(());
        }
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(ApiError {
                code: ErrorCode::Unauthenticated,
                message: "ADMIN_TOKEN is not configured; set ADMIN_TOKEN to access admin endpoints"
                    .to_owned(),
            }),
        ));
    }

    let provided = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(str::trim);

    if provided == Some(expected) {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(ApiError {
                code: ErrorCode::Unauthenticated,
                message: "invalid or missing admin bearer token".to_owned(),
            }),
        ))
    }
}

pub async fn overview_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<OverviewResponse>, (StatusCode, Json<ApiError>)> {
    verify_admin_token(&headers)?;

    let (projects, devices, records, changes, processed_operations, open_conflicts): (
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = sqlx::query_as(
        "SELECT
            (SELECT COUNT(*) FROM projects),
            (SELECT COUNT(*) FROM devices),
            (SELECT COUNT(*) FROM server_records),
            (SELECT COUNT(*) FROM change_log),
            (SELECT COUNT(*) FROM processed_operations),
            (SELECT COUNT(*) FROM conflict_events WHERE status = 'open')",
    )
    .fetch_one(&state.pool)
    .await
    .map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError {
                code: ErrorCode::TemporaryUnavailable,
                message: "failed to query overview metrics".to_owned(),
            }),
        )
    })?;

    Ok(Json(OverviewResponse {
        status: "ok",
        projects,
        devices,
        records,
        changes,
        processed_operations,
        open_conflicts,
    }))
}

pub async fn projects_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ProjectSummary>>, (StatusCode, Json<ApiError>)> {
    verify_admin_token(&headers)?;

    let rows: Vec<(String, String, String, i64, i64)> = sqlx::query_as(
        "SELECT
            p.project_id,
            p.name,
            p.created_at::TEXT,
            (SELECT COUNT(*) FROM devices d WHERE d.project_id = p.project_id),
            (SELECT COUNT(*) FROM server_records r WHERE r.project_id = p.project_id)
         FROM projects p
         ORDER BY p.created_at DESC
         LIMIT 100",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError {
                code: ErrorCode::TemporaryUnavailable,
                message: "failed to list projects".to_owned(),
            }),
        )
    })?;

    let items = rows
        .into_iter()
        .map(
            |(project_id, name, created_at, device_count, record_count)| ProjectSummary {
                project_id,
                name,
                created_at,
                device_count,
                record_count,
            },
        )
        .collect();

    Ok(Json(items))
}

type ChangeRow = (
    i64,
    String,
    String,
    String,
    String,
    i64,
    SqlxJson<Value>,
    String,
);

pub async fn changes_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ChangesQuery>,
) -> Result<Json<Vec<AdminChangeItem>>, (StatusCode, Json<ApiError>)> {
    verify_admin_token(&headers)?;

    let limit = query.limit.unwrap_or(50).clamp(1, 200);

    let rows: Vec<ChangeRow> = sqlx::query_as(
        "SELECT server_sequence, project_id, operation_id, collection, record_id,
                    result_version, payload, created_at::TEXT
             FROM change_log
             ORDER BY server_sequence DESC
             LIMIT $1",
    )
    .bind(i64::from(limit))
    .fetch_all(&state.pool)
    .await
    .map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError {
                code: ErrorCode::TemporaryUnavailable,
                message: "failed to list recent changes".to_owned(),
            }),
        )
    })?;

    let items = rows
        .into_iter()
        .map(
            |(
                server_sequence,
                project_id,
                operation_id,
                collection,
                record_id,
                result_version,
                SqlxJson(payload),
                created_at,
            )| AdminChangeItem {
                server_sequence,
                project_id,
                operation_id,
                collection,
                record_id,
                result_version,
                payload,
                created_at,
            },
        )
        .collect();

    Ok(Json(items))
}

type ConflictRow = (
    i64,
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
    SqlxJson<Value>,
    SqlxJson<Value>,
    String,
    Option<String>,
    String,
    Option<String>,
);

pub async fn conflicts_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ConflictsQuery>,
) -> Result<Json<Vec<AdminConflictItem>>, (StatusCode, Json<ApiError>)> {
    verify_admin_token(&headers)?;

    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let status_filter = query.status.as_deref().unwrap_or("all");

    let rows: Vec<ConflictRow> =
        match status_filter {
            "open" | "resolved" => sqlx::query_as(
                "SELECT conflict_id, project_id, device_id, operation_id, collection, record_id,
                        base_version, server_version, client_mutation, server_data, status,
                        resolution, created_at::TEXT, resolved_at::TEXT
                 FROM conflict_events
                 WHERE status = $1
                 ORDER BY created_at DESC, conflict_id DESC
                 LIMIT $2",
            )
            .bind(status_filter)
            .bind(i64::from(limit))
            .fetch_all(&state.pool)
            .await,
            _ => sqlx::query_as(
                "SELECT conflict_id, project_id, device_id, operation_id, collection, record_id,
                        base_version, server_version, client_mutation, server_data, status,
                        resolution, created_at::TEXT, resolved_at::TEXT
                 FROM conflict_events
                 ORDER BY CASE WHEN status = 'open' THEN 0 ELSE 1 END,
                          created_at DESC, conflict_id DESC
                 LIMIT $1",
            )
            .bind(i64::from(limit))
            .fetch_all(&state.pool)
            .await,
        }
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(ApiError {
                    code: ErrorCode::TemporaryUnavailable,
                    message: "failed to list conflict events".to_owned(),
                }),
            )
        })?;

    let items = rows
        .into_iter()
        .map(
            |(
                conflict_id,
                project_id,
                device_id,
                operation_id,
                collection,
                record_id,
                base_version,
                server_version,
                SqlxJson(client_mutation),
                SqlxJson(server_data),
                status,
                resolution,
                created_at,
                resolved_at,
            )| AdminConflictItem {
                conflict_id,
                project_id,
                device_id,
                operation_id,
                collection,
                record_id,
                base_version,
                server_version,
                client_mutation,
                server_data,
                status,
                resolution,
                created_at,
                resolved_at,
            },
        )
        .collect();

    Ok(Json(items))
}

type StoredConflictTarget = (String, String, String, SqlxJson<Value>, String);

pub async fn resolve_conflict_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(conflict_id): Path<i64>,
    Extension(notifier): Extension<broadcast::Sender<ChangeHint>>,
    Json(req): Json<ResolveConflictRequest>,
) -> Result<Json<ResolveConflictResponse>, (StatusCode, Json<ApiError>)> {
    verify_admin_token(&headers)?;

    let mut tx = state.pool.begin().await.map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError {
                code: ErrorCode::TemporaryUnavailable,
                message: "failed to begin conflict resolution transaction".to_owned(),
            }),
        )
    })?;

    let row: Option<StoredConflictTarget> = sqlx::query_as(
        "SELECT project_id, collection, record_id, client_mutation, status
         FROM conflict_events
         WHERE conflict_id = $1
         FOR UPDATE",
    )
    .bind(conflict_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError {
                code: ErrorCode::TemporaryUnavailable,
                message: "failed to load conflict event".to_owned(),
            }),
        )
    })?;

    let Some((project_id, collection, record_id, SqlxJson(client_mutation_val), status)) = row
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ApiError {
                code: ErrorCode::ValidationFailed,
                message: "conflict event not found".to_owned(),
            }),
        ));
    };

    if status != "open" {
        return Err((
            StatusCode::CONFLICT,
            Json(ApiError {
                code: ErrorCode::ValidationFailed,
                message: "conflict event is already resolved".to_owned(),
            }),
        ));
    }

    match req.strategy {
        ConflictResolutionStrategy::KeepServer => {
            sqlx::query(
                "UPDATE conflict_events
                 SET status = 'resolved', resolution = 'keep_server', resolved_at = NOW()
                 WHERE conflict_id = $1",
            )
            .bind(conflict_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(ApiError {
                        code: ErrorCode::TemporaryUnavailable,
                        message: "failed to update conflict status".to_owned(),
                    }),
                )
            })?;

            tx.commit().await.map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(ApiError {
                        code: ErrorCode::TemporaryUnavailable,
                        message: "failed to commit conflict resolution".to_owned(),
                    }),
                )
            })?;

            Ok(Json(ResolveConflictResponse {
                conflict_id,
                status: "resolved",
                resolution: "keep_server",
                result_version: None,
                server_sequence: None,
            }))
        }
        ConflictResolutionStrategy::ForceClient => {
            // Serialize against concurrent sync pushes for this project so change_log sequences
            // commit strictly in order.
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(&project_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(ApiError {
                            code: ErrorCode::TemporaryUnavailable,
                            message: "failed to acquire project lock".to_owned(),
                        }),
                    )
                })?;

            let mutation: Mutation = serde_json::from_value(client_mutation_val).map_err(|_| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(ApiError {
                        code: ErrorCode::ValidationFailed,
                        message: "stored client mutation is invalid".to_owned(),
                    }),
                )
            })?;

            let current: Option<(i64, SqlxJson<Value>, bool)> = sqlx::query_as(
                "SELECT version, data, (deleted_at IS NOT NULL) AS is_deleted
                 FROM server_records
                 WHERE project_id = $1 AND collection = $2 AND record_id = $3
                 FOR UPDATE",
            )
            .bind(&project_id)
            .bind(&collection)
            .bind(&record_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(ApiError {
                        code: ErrorCode::TemporaryUnavailable,
                        message: "failed to lock server record".to_owned(),
                    }),
                )
            })?;

            let current_ref = current
                .as_ref()
                .map(|(ver, SqlxJson(data), is_deleted)| (*ver as u64, data, *is_deleted));

            let (result_version, change_payload) = match evaluate_mutation(
                ConflictPolicy::LastWriteWins,
                current_ref,
                0,
                &mutation,
            ) {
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
                    .bind(&project_id)
                    .bind(&collection)
                    .bind(&record_id)
                    .bind(next_version as i64)
                    .bind(SqlxJson(&data))
                    .execute(&mut *tx)
                    .await
                    .map_err(|_| {
                        (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(ApiError {
                                code: ErrorCode::TemporaryUnavailable,
                                message: "failed to apply client mutation".to_owned(),
                            }),
                        )
                    })?;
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
                    .bind(&project_id)
                    .bind(&collection)
                    .bind(&record_id)
                    .bind(next_version as i64)
                    .execute(&mut *tx)
                    .await
                    .map_err(|_| {
                        (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(ApiError {
                                code: ErrorCode::TemporaryUnavailable,
                                message: "failed to apply client delete".to_owned(),
                            }),
                        )
                    })?;
                    (next_version, json!({ "_deleted": true }))
                }
                ConflictDecision::NotFound | ConflictDecision::Conflict { .. } => {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        Json(ApiError {
                            code: ErrorCode::ValidationFailed,
                            message: "cannot force-apply stored client mutation".to_owned(),
                        }),
                    ));
                }
            };

            let resolution_op_id = Uuid::now_v7().to_string();
            let (server_sequence,): (i64,) = sqlx::query_as(
                "INSERT INTO change_log (project_id, operation_id, collection, record_id, result_version, payload)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 RETURNING server_sequence",
            )
            .bind(&project_id)
            .bind(&resolution_op_id)
            .bind(&collection)
            .bind(&record_id)
            .bind(result_version as i64)
            .bind(SqlxJson(&change_payload))
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(ApiError {
                        code: ErrorCode::TemporaryUnavailable,
                        message: "failed to append resolution change log".to_owned(),
                    }),
                )
            })?;

            sqlx::query(
                "UPDATE conflict_events
                 SET status = 'resolved', resolution = 'force_client', resolved_at = NOW()
                 WHERE conflict_id = $1",
            )
            .bind(conflict_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(ApiError {
                        code: ErrorCode::TemporaryUnavailable,
                        message: "failed to update conflict status".to_owned(),
                    }),
                )
            })?;

            tx.commit().await.map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(ApiError {
                        code: ErrorCode::TemporaryUnavailable,
                        message: "failed to commit conflict resolution".to_owned(),
                    }),
                )
            })?;

            let _ = notifier.send(ChangeHint {
                project_id,
                server_sequence: server_sequence as u64,
            });

            Ok(Json(ResolveConflictResponse {
                conflict_id,
                status: "resolved",
                resolution: "force_client",
                result_version: Some(result_version),
                server_sequence: Some(server_sequence as u64),
            }))
        }
    }
}
