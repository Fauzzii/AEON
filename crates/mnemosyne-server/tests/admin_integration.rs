use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use mnemosyne_server::auth::sha256_hex;
use mnemosyne_server::{AppState, build_router, connect_and_migrate};
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

#[tokio::test]
async fn admin_endpoints_return_overview_projects_and_changes_without_token_hashes() {
    dotenvy::dotenv().ok();
    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL must be set (run `docker compose up -d postgres`)");
    let pool = connect_and_migrate(&database_url)
        .await
        .expect("connect and migrate");

    let project_id = format!("proj_{}", Uuid::now_v7());
    let token_hash = sha256_hex(format!("tok_{}", Uuid::now_v7()).as_bytes());
    sqlx::query("INSERT INTO projects (project_id, name, api_token_hash) VALUES ($1, $2, $3)")
        .bind(&project_id)
        .bind("Admin API Test")
        .bind(&token_hash)
        .execute(&pool)
        .await
        .expect("insert project");

    // 1. GET /v1/admin/overview
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/admin/overview")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("oneshot overview");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    let overview: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(overview["status"], "ok");
    assert!(overview["projects"].as_i64().unwrap_or(0) >= 1);

    // 2. GET /v1/admin/projects (must not leak api_token_hash)
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/admin/projects")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("oneshot projects");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    let body_str = String::from_utf8_lossy(&body);
    assert!(body_str.contains(&project_id));
    assert!(!body_str.contains(&token_hash));

    // 3. GET /v1/admin/changes?limit=5
    let app = build_router(AppState { pool });
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/admin/changes?limit=5")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("oneshot changes");
    assert_eq!(resp.status(), StatusCode::OK);
}
