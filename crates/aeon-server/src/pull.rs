use aeon_core::{CollectionName, ProjectId, RecordId};
use aeon_protocol::{
    ChangeRecord, DEFAULT_PULL_LIMIT, ErrorCode, PROTOCOL_VERSION_V0_1, PullResponse,
};
use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::Value;
use sqlx::types::Json as SqlxJson;

use crate::AppState;
use crate::auth::{ApiError, AuthenticatedProject};

const MAX_PULL_LIMIT: u32 = 500;

#[derive(Debug, Deserialize)]
pub struct PullQuery {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

pub fn encode_cursor(project_id: &ProjectId, server_sequence: u64) -> String {
    let raw = format!("v1:{}:{server_sequence}", project_id.as_str());
    URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

pub fn decode_cursor(cursor: &str, expected_project_id: &ProjectId) -> Option<u64> {
    let bytes = URL_SAFE_NO_PAD.decode(cursor).ok()?;
    let raw = String::from_utf8(bytes).ok()?;
    let mut parts = raw.splitn(3, ':');
    let version = parts.next()?;
    let project_id = parts.next()?;
    let seq_str = parts.next()?;

    if version != "v1" || project_id != expected_project_id.as_str() {
        return None;
    }

    seq_str.parse::<u64>().ok()
}

pub async fn pull_handler(
    State(state): State<AppState>,
    auth: AuthenticatedProject,
    Query(query): Query<PullQuery>,
) -> Result<Json<PullResponse>, (StatusCode, Json<ApiError>)> {
    let after_seq = match query.cursor.as_deref().filter(|c| !c.is_empty()) {
        None => 0_u64,
        Some(cursor) => decode_cursor(cursor, &auth.project_id).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(ApiError {
                    code: ErrorCode::CursorExpired,
                    message: "invalid or out-of-scope cursor; resync required".to_owned(),
                }),
            )
        })?,
    };

    let limit = query
        .limit
        .unwrap_or(DEFAULT_PULL_LIMIT)
        .clamp(1, MAX_PULL_LIMIT);

    let after_seq_i64 = i64::try_from(after_seq).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(ApiError {
                code: ErrorCode::CursorExpired,
                message: "invalid or out-of-range cursor; resync required".to_owned(),
            }),
        )
    })?;

    // Fetch limit + 1 rows to determine `has_more` without an extra COUNT query.
    let rows: Vec<(i64, String, String, i64, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT server_sequence, collection, record_id, result_version, payload
         FROM change_log
         WHERE project_id = $1 AND server_sequence > $2
         ORDER BY server_sequence ASC
         LIMIT $3",
    )
    .bind(auth.project_id.as_str())
    .bind(after_seq_i64)
    .bind(i64::from(limit) + 1)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError {
                code: ErrorCode::TemporaryUnavailable,
                message: "failed to read change feed".to_owned(),
            }),
        )
    })?;

    let has_more = rows.len() > limit as usize;
    let page_rows = rows.into_iter().take(limit as usize);

    let mut changes = Vec::new();
    let mut last_seq = after_seq;

    for (seq, collection_str, record_id_str, result_version, SqlxJson(payload)) in page_rows {
        let seq_u64 = seq as u64;
        last_seq = seq_u64;

        let collection = CollectionName::new(collection_str).map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiError {
                    code: ErrorCode::TemporaryUnavailable,
                    message: "stored collection name is invalid".to_owned(),
                }),
            )
        })?;
        let record_id = RecordId::new(record_id_str).map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiError {
                    code: ErrorCode::TemporaryUnavailable,
                    message: "stored record id is invalid".to_owned(),
                }),
            )
        })?;

        changes.push(ChangeRecord {
            change_id: format!("change_{seq_u64}"),
            server_sequence: seq_u64,
            collection,
            record_id,
            result_version: result_version as u64,
            payload,
        });
    }

    let next_cursor = encode_cursor(&auth.project_id, last_seq);

    Ok(Json(PullResponse {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        changes,
        next_cursor,
        has_more,
    }))
}
