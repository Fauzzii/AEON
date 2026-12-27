use aeon_server::auth::sha256_hex;
use aeon_server::{AppState, build_router, connect_and_migrate};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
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

    let admin_secret = format!("adm_{}", Uuid::now_v7());
    // SAFETY: integration test binary runs a single test function.
    unsafe {
        std::env::set_var("ADMIN_TOKEN", &admin_secret);
    }

    let project_id = format!("proj_{}", Uuid::now_v7());
    let token_hash = sha256_hex(format!("tok_{}", Uuid::now_v7()).as_bytes());
    sqlx::query("INSERT INTO projects (project_id, name, api_token_hash) VALUES ($1, $2, $3)")
        .bind(&project_id)
        .bind("Admin API Test")
        .bind(&token_hash)
        .execute(&pool)
        .await
        .expect("insert project");

    // 0. Unauthenticated admin request must fail closed with 401
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/admin/overview")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("oneshot unauth overview");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let auth_header = format!("Bearer {admin_secret}");

    // 1. GET /v1/admin/overview
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/admin/overview")
                .header("authorization", &auth_header)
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
                .header("authorization", &auth_header)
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
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/admin/changes?limit=5")
                .header("authorization", &auth_header)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("oneshot changes");
    assert_eq!(resp.status(), StatusCode::OK);

    // 4. Stale push records a conflict_event, and admin can list & resolve it via force_client
    let raw_token = format!("tok_conflict_{}", Uuid::now_v7());
    let conflict_project = format!("proj_{}", Uuid::now_v7());
    sqlx::query("INSERT INTO projects (project_id, name, api_token_hash) VALUES ($1, $2, $3)")
        .bind(&conflict_project)
        .bind("Conflict Resolution Test")
        .bind(sha256_hex(raw_token.as_bytes()))
        .execute(&pool)
        .await
        .expect("insert conflict project");

    // Create item v1
    let create_body = serde_json::json!({
        "protocol_version": "0.1",
        "operations": [{
            "operation_id": Uuid::now_v7().to_string(),
            "project_id": conflict_project,
            "device_id": "dev_a",
            "client_sequence": 1,
            "collection": "inventory",
            "record_id": "item_1",
            "mutation": { "type": "create", "data": { "qty": 10 } },
            "base_version": 0,
            "schema_version": 1,
            "created_at": "2026-12-27T00:00:00Z"
        }]
    });
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/sync/push")
                .header("authorization", format!("Bearer {raw_token}"))
                .header("content-type", "application/json")
                .body(Body::from(create_body.to_string()))
                .expect("req"),
        )
        .await
        .expect("push create");
    assert_eq!(resp.status(), StatusCode::OK);

    // Update item v1 -> v2
    let update_body = serde_json::json!({
        "protocol_version": "0.1",
        "operations": [{
            "operation_id": Uuid::now_v7().to_string(),
            "project_id": conflict_project,
            "device_id": "dev_a",
            "client_sequence": 2,
            "collection": "inventory",
            "record_id": "item_1",
            "mutation": { "type": "update", "patch": { "qty": 7 } },
            "base_version": 1,
            "schema_version": 1,
            "created_at": "2026-12-27T00:01:00Z"
        }]
    });
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/sync/push")
                .header("authorization", format!("Bearer {raw_token}"))
                .header("content-type", "application/json")
                .body(Body::from(update_body.to_string()))
                .expect("req"),
        )
        .await
        .expect("push update");
    assert_eq!(resp.status(), StatusCode::OK);

    // Stale update from dev_b with base_version 1 -> triggers conflict_event
    let stale_op_id = Uuid::now_v7().to_string();
    let stale_body = serde_json::json!({
        "protocol_version": "0.1",
        "operations": [{
            "operation_id": stale_op_id,
            "project_id": conflict_project,
            "device_id": "dev_b",
            "client_sequence": 1,
            "collection": "inventory",
            "record_id": "item_1",
            "mutation": { "type": "update", "patch": { "qty": 4 } },
            "base_version": 1,
            "schema_version": 1,
            "created_at": "2026-12-27T00:02:00Z"
        }]
    });
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/sync/push")
                .header("authorization", format!("Bearer {raw_token}"))
                .header("content-type", "application/json")
                .body(Body::from(stale_body.to_string()))
                .expect("req"),
        )
        .await
        .expect("push stale");
    assert_eq!(resp.status(), StatusCode::OK);

    // Retrying the exact same stale operation_id must be idempotent (no duplicate conflict_events)
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/sync/push")
                .header("authorization", format!("Bearer {raw_token}"))
                .header("content-type", "application/json")
                .body(Body::from(stale_body.to_string()))
                .expect("req"),
        )
        .await
        .expect("retry stale");
    assert_eq!(resp.status(), StatusCode::OK);

    // GET /v1/admin/conflicts?status=open
    let app = build_router(AppState { pool: pool.clone() });
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/admin/conflicts?status=open&limit=20")
                .header("authorization", &auth_header)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("list conflicts");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    let conflicts: Vec<Value> = serde_json::from_slice(&body).expect("json");
    let matching: Vec<&Value> = conflicts
        .iter()
        .filter(|c| c["operation_id"] == stale_op_id)
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "retrying stale op must not duplicate conflict_events"
    );
    let conflict = matching[0];
    let conflict_id = conflict["conflict_id"].as_i64().expect("conflict_id");
    assert_eq!(conflict["server_version"], 2);

    // POST /v1/admin/conflicts/{conflict_id}/resolve with force_client
    let app = build_router(AppState { pool });
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/v1/admin/conflicts/{conflict_id}/resolve"))
                .header("authorization", &auth_header)
                .header("content-type", "application/json")
                .body(Body::from(r#"{"strategy":"force_client"}"#))
                .expect("req"),
        )
        .await
        .expect("resolve conflict");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    let resolved: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(resolved["status"], "resolved");
    assert_eq!(resolved["resolution"], "force_client");
    assert_eq!(resolved["result_version"], 3);
}
