use std::env;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use mnemosyne_protocol::ErrorCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::types::Json as SqlxJson;

use crate::AppState;
use crate::auth::ApiError;

#[derive(Debug, Serialize)]
pub struct OverviewResponse {
    pub status: &'static str,
    pub projects: i64,
    pub devices: i64,
    pub records: i64,
    pub changes: i64,
    pub processed_operations: i64,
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

#[derive(Debug, Deserialize)]
pub struct ChangesQuery {
    pub limit: Option<u32>,
}

fn verify_admin_token(headers: &HeaderMap) -> Result<(), (StatusCode, Json<ApiError>)> {
    let Ok(expected) = env::var("ADMIN_TOKEN") else {
        return Ok(());
    };
    if expected.trim().is_empty() {
        return Ok(());
    }

    let provided = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(str::trim);

    if provided == Some(expected.trim()) {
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

    let (projects, devices, records, changes, processed_operations): (i64, i64, i64, i64, i64) =
        sqlx::query_as(
            "SELECT
                (SELECT COUNT(*) FROM projects),
                (SELECT COUNT(*) FROM devices),
                (SELECT COUNT(*) FROM server_records),
                (SELECT COUNT(*) FROM change_log),
                (SELECT COUNT(*) FROM processed_operations)",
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
