use std::fmt::Write as _;

use aeon_core::ProjectId;
use aeon_protocol::ErrorCode;
use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::AppState;

#[derive(Debug, Serialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct AuthenticatedProject {
    pub project_id: ProjectId,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest
        .iter()
        .fold(String::with_capacity(64), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

pub async fn authenticate_token(
    pool: &sqlx::PgPool,
    token: &str,
) -> Result<AuthenticatedProject, (StatusCode, Json<ApiError>)> {
    let token = token.trim();
    if token.is_empty() {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(ApiError {
                code: ErrorCode::Unauthenticated,
                message: "expected non-empty Bearer token".to_owned(),
            }),
        ));
    }

    let token_hash = sha256_hex(token.as_bytes());

    let row: Option<(String,)> =
        sqlx::query_as("SELECT project_id FROM projects WHERE api_token_hash = $1")
            .bind(&token_hash)
            .fetch_optional(pool)
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(ApiError {
                        code: ErrorCode::TemporaryUnavailable,
                        message: "failed to verify credentials".to_owned(),
                    }),
                )
            })?;

    let Some((project_id_str,)) = row else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(ApiError {
                code: ErrorCode::Unauthenticated,
                message: "invalid credentials".to_owned(),
            }),
        ));
    };

    let project_id = ProjectId::new(project_id_str).map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiError {
                code: ErrorCode::TemporaryUnavailable,
                message: "stored project id is invalid".to_owned(),
            }),
        )
    })?;

    Ok(AuthenticatedProject { project_id })
}

impl FromRequestParts<AppState> for AuthenticatedProject {
    type Rejection = (StatusCode, Json<ApiError>);

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(ApiError {
                        code: ErrorCode::Unauthenticated,
                        message: "missing authorization header".to_owned(),
                    }),
                )
            })?;

        let token = header
            .strip_prefix("Bearer ")
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(ApiError {
                        code: ErrorCode::Unauthenticated,
                        message: "expected Bearer token".to_owned(),
                    }),
                )
            })?;

        authenticate_token(&state.pool, token).await
    }
}
