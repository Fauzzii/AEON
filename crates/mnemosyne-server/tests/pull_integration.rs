use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use mnemosyne_core::{
    CollectionName, DeviceId, Mutation, OperationEnvelope, OperationId, ProjectId, RecordId,
};
use mnemosyne_protocol::{PROTOCOL_VERSION_V0_1, PullResponse, PushRequest};
use mnemosyne_server::auth::sha256_hex;
use mnemosyne_server::{AppState, build_router, connect_and_migrate};
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn setup_test_project() -> (PgPool, ProjectId, String) {
    dotenvy::dotenv().ok();
    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL must be set (run `docker compose up -d postgres`)");
    let pool = connect_and_migrate(&database_url)
        .await
        .expect("connect and migrate postgres");

    let project_id_str = format!("proj_{}", Uuid::now_v7());
    let raw_token = format!("tok_{}", Uuid::now_v7());
    let token_hash = sha256_hex(raw_token.as_bytes());

    sqlx::query("INSERT INTO projects (project_id, name, api_token_hash) VALUES ($1, $2, $3)")
        .bind(&project_id_str)
        .bind("Pull Test Project")
        .bind(&token_hash)
        .execute(&pool)
        .await
        .expect("insert test project");

    let project_id = ProjectId::new(project_id_str).expect("valid project id");
    (pool, project_id, raw_token)
}

async fn send_push(pool: PgPool, token: &str, req: &PushRequest) -> StatusCode {
    let app = build_router(AppState { pool });
    let body = serde_json::to_vec(req).expect("serialize push");
    let http_req = Request::builder()
        .method("POST")
        .uri("/v1/sync/push")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body))
        .expect("build push req");

    app.oneshot(http_req).await.expect("oneshot push").status()
}

async fn send_pull(
    pool: PgPool,
    token: &str,
    cursor: Option<&str>,
    limit: u32,
) -> (StatusCode, Vec<u8>) {
    let app = build_router(AppState { pool });
    let uri = match cursor {
        Some(c) => format!("/v1/sync/pull?cursor={c}&limit={limit}"),
        None => format!("/v1/sync/pull?limit={limit}"),
    };
    let http_req = Request::builder()
        .method("GET")
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("build pull req");

    let resp = app.oneshot(http_req).await.expect("oneshot pull");
    let status = resp.status();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes()
        .to_vec();
    (status, bytes)
}

#[tokio::test]
async fn pull_paginates_changes_with_opaque_cursor_and_isolates_projects() {
    let (pool, project_a, token_a) = setup_test_project().await;
    let (_, _project_b, token_b) = setup_test_project().await;

    // Push 3 items into Project A
    let ops: Vec<OperationEnvelope> = (1..=3)
        .map(|i| OperationEnvelope {
            operation_id: OperationId::new(),
            project_id: project_a.clone(),
            device_id: DeviceId::new("dev_1").expect("device"),
            client_sequence: i,
            collection: CollectionName::new("inventory_items").expect("collection"),
            record_id: RecordId::new(format!("item_{i}")).expect("record"),
            mutation: Mutation::Create {
                data: json!({ "name": format!("Item {i}"), "quantity": i * 10 }),
            },
            base_version: 0,
            schema_version: 1,
            created_at: Utc::now(),
        })
        .collect();

    let push_status = send_push(
        pool.clone(),
        &token_a,
        &PushRequest {
            protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
            operations: ops,
        },
    )
    .await;
    assert_eq!(push_status, StatusCode::OK);

    let (s1, b1) = send_pull(pool.clone(), &token_a, None, 2).await;
    assert_eq!(s1, StatusCode::OK);
    let page1: PullResponse = serde_json::from_slice(&b1).expect("parse page1");
    assert_eq!(page1.changes.len(), 2);
    assert!(page1.has_more);
    assert_eq!(page1.changes[0].record_id.as_str(), "item_1");
    assert_eq!(page1.changes[1].record_id.as_str(), "item_2");

    // Page 2: resume with page1.next_cursor -> 1 change, has_more = false
    let (s2, b2) = send_pull(pool.clone(), &token_a, Some(&page1.next_cursor), 2).await;
    assert_eq!(s2, StatusCode::OK);
    let page2: PullResponse = serde_json::from_slice(&b2).expect("parse page2");
    assert_eq!(page2.changes.len(), 1);
    assert!(!page2.has_more);
    assert_eq!(page2.changes[0].record_id.as_str(), "item_3");

    // Page 3: caught up -> 0 changes, has_more = false
    let (s3, b3) = send_pull(pool.clone(), &token_a, Some(&page2.next_cursor), 2).await;
    assert_eq!(s3, StatusCode::OK);
    let page3: PullResponse = serde_json::from_slice(&b3).expect("parse page3");
    assert!(page3.changes.is_empty());
    assert!(!page3.has_more);

    let (s_cross, _) = send_pull(pool.clone(), &token_b, Some(&page1.next_cursor), 10).await;
    assert_eq!(s_cross, StatusCode::BAD_REQUEST);

    let (s_b, b_b) = send_pull(pool, &token_b, None, 10).await;
    assert_eq!(s_b, StatusCode::OK);
    let page_b: PullResponse = serde_json::from_slice(&b_b).expect("parse page_b");
    assert!(page_b.changes.is_empty());
}
