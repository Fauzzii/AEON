pub mod admin;
pub mod auth;
pub mod config;
pub mod error;
pub mod pull;
pub mod push;
pub mod ws;

use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Serialize;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::broadcast;
use tower_http::cors::CorsLayer;

use crate::error::ServerError;

#[derive(Debug, Clone)]
pub struct AppState {
    pub pool: PgPool,
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
}

pub async fn connect_and_migrate(database_url: &str) -> Result<PgPool, ServerError> {
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(5))
        .connect(database_url)
        .await?;

    sqlx::migrate!("./migrations").run(&pool).await?;

    Ok(pool)
}

pub fn build_router(state: AppState) -> Router {
    let (notifier, _) = broadcast::channel::<ws::ChangeHint>(256);

    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/v1/sync/push", post(push::push_handler))
        .route("/v1/sync/pull", get(pull::pull_handler))
        .route("/v1/sync/ws", get(ws::ws_handler))
        .route("/v1/admin/overview", get(admin::overview_handler))
        .route("/v1/admin/projects", get(admin::projects_handler))
        .route("/v1/admin/changes", get(admin::changes_handler))
        .route("/v1/admin/conflicts", get(admin::conflicts_handler))
        .route(
            "/v1/admin/conflicts/{conflict_id}/resolve",
            post(admin::resolve_conflict_handler),
        )
        .layer(Extension(notifier))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn ready(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    match sqlx::query("SELECT 1").execute(&state.pool).await {
        Ok(_) => (StatusCode::OK, Json(HealthResponse { status: "ready" })),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HealthResponse {
                status: "unavailable",
            }),
        ),
    }
}
