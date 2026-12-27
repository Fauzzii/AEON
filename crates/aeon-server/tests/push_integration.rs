use aeon_core::{
    CollectionName, DeviceId, Mutation, OperationEnvelope, OperationId, ProjectId, RecordId,
};
use aeon_protocol::{
    ErrorCode, OperationOutcome, PROTOCOL_VERSION_V0_1, PushRequest, PushResponse,
};
use aeon_server::auth::sha256_hex;
use aeon_server::{AppState, build_router, connect_and_migrate};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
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
        .bind("Integration Test Project")
        .bind(&token_hash)
        .execute(&pool)
        .await
        .expect("insert test project");

    let project_id = ProjectId::new(project_id_str).expect("valid project id");
    (pool, project_id, raw_token)
}

fn make_op(
    operation_id: OperationId,
    project_id: &ProjectId,
    device_id: &str,
    record_id: &str,
    mutation: Mutation,
    base_version: u64,
) -> OperationEnvelope {
    OperationEnvelope {
        operation_id,
        project_id: project_id.clone(),
        device_id: DeviceId::new(device_id).expect("device id"),
        client_sequence: 1,
        collection: CollectionName::new("inventory_items").expect("collection"),
        record_id: RecordId::new(record_id).expect("record id"),
        mutation,
        base_version,
        schema_version: 1,
        created_at: Utc::now(),
    }
}

async fn send_push(pool: PgPool, token: Option<&str>, req: &PushRequest) -> (StatusCode, Vec<u8>) {
    let app = build_router(AppState { pool });
    let mut builder = Request::builder()
        .method("POST")
        .uri("/v1/sync/push")
        .header("content-type", "application/json");

    if let Some(t) = token {
        builder = builder.header("authorization", format!("Bearer {t}"));
    }

    let body = serde_json::to_vec(req).expect("serialize push request");
    let http_req = builder.body(Body::from(body)).expect("build request");

    let resp = app.oneshot(http_req).await.expect("router oneshot");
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
async fn push_accepts_and_replays_idempotently() {
    let (pool, project_id, token) = setup_test_project().await;
    let op_id = OperationId::new();
    let op = make_op(
        op_id,
        &project_id,
        "dev_1",
        "item_1",
        Mutation::Create {
            data: json!({ "name": "Laptop", "quantity": 5 }),
        },
        0,
    );
    let req = PushRequest {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        operations: vec![op],
    };

    // First submission -> accepted
    let (status1, body1) = send_push(pool.clone(), Some(&token), &req).await;
    assert_eq!(status1, StatusCode::OK);
    let resp1: PushResponse = serde_json::from_slice(&body1).expect("parse resp1");
    let seq1 = match &resp1.outcomes[0] {
        OperationOutcome::Accepted {
            operation_id,
            server_sequence,
            result_version,
        } => {
            assert_eq!(*operation_id, op_id);
            assert_eq!(*result_version, 1);
            *server_sequence
        }
        other => panic!("expected Accepted, got {other:?}"),
    };

    // Exact replay -> already_accepted with the exact same server_sequence
    let (status2, body2) = send_push(pool.clone(), Some(&token), &req).await;
    assert_eq!(status2, StatusCode::OK);
    let resp2: PushResponse = serde_json::from_slice(&body2).expect("parse resp2");
    assert_eq!(
        resp2.outcomes[0],
        OperationOutcome::AlreadyAccepted {
            operation_id: op_id,
            server_sequence: seq1,
            result_version: 1,
        }
    );

    // Verify only 1 change_log row was created
    let (change_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM change_log WHERE project_id = $1")
            .bind(project_id.as_str())
            .fetch_one(&pool)
            .await
            .expect("count change_log");
    assert_eq!(change_count, 1);
}

#[tokio::test]
async fn push_rejects_idempotency_key_reuse_with_different_payload() {
    let (pool, project_id, token) = setup_test_project().await;
    let op_id = OperationId::new();

    let req1 = PushRequest {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        operations: vec![make_op(
            op_id,
            &project_id,
            "dev_1",
            "item_1",
            Mutation::Create {
                data: json!({ "name": "Mouse", "quantity": 10 }),
            },
            0,
        )],
    };
    let (s1, _) = send_push(pool.clone(), Some(&token), &req1).await;
    assert_eq!(s1, StatusCode::OK);

    // Same operation_id, different payload
    let req2 = PushRequest {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        operations: vec![make_op(
            op_id,
            &project_id,
            "dev_1",
            "item_1",
            Mutation::Create {
                data: json!({ "name": "Mouse", "quantity": 999 }),
            },
            0,
        )],
    };
    let (s2, body2) = send_push(pool, Some(&token), &req2).await;
    assert_eq!(s2, StatusCode::OK);
    let resp2: PushResponse = serde_json::from_slice(&body2).expect("parse resp2");
    assert_eq!(
        resp2.outcomes[0],
        OperationOutcome::Rejected {
            operation_id: op_id,
            code: ErrorCode::IdempotencyKeyReuse,
            retryable: false,
        }
    );
}

#[tokio::test]
async fn push_detects_stale_base_version_conflict() {
    let (pool, project_id, token) = setup_test_project().await;

    // 1. Create record (version -> 1)
    let create_req = PushRequest {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        operations: vec![make_op(
            OperationId::new(),
            &project_id,
            "dev_1",
            "item_1",
            Mutation::Create {
                data: json!({ "name": "Keyboard", "quantity": 10 }),
            },
            0,
        )],
    };
    let (s, _) = send_push(pool.clone(), Some(&token), &create_req).await;
    assert_eq!(s, StatusCode::OK);

    // 2. Device 1 updates from base_version 1 (version -> 2)
    let update1 = PushRequest {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        operations: vec![make_op(
            OperationId::new(),
            &project_id,
            "dev_1",
            "item_1",
            Mutation::Update {
                patch: json!({ "quantity": 8 }),
            },
            1,
        )],
    };
    let (s, _) = send_push(pool.clone(), Some(&token), &update1).await;
    assert_eq!(s, StatusCode::OK);

    // 3. Device 2 sends stale update with base_version 1 -> Conflict (current_version: 2)
    let stale_op_id = OperationId::new();
    let stale_req = PushRequest {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        operations: vec![make_op(
            stale_op_id,
            &project_id,
            "dev_2",
            "item_1",
            Mutation::Update {
                patch: json!({ "quantity": 3 }),
            },
            1,
        )],
    };
    let (s, body) = send_push(pool.clone(), Some(&token), &stale_req).await;
    assert_eq!(s, StatusCode::OK);
    let resp: PushResponse = serde_json::from_slice(&body).expect("parse resp");
    assert_eq!(
        resp.outcomes[0],
        OperationOutcome::Conflict {
            operation_id: stale_op_id,
            code: ErrorCode::StaleBaseVersion,
            current_version: 2,
            server_data: Some(json!({ "name": "Keyboard", "quantity": 8 })),
            server_deleted: false,
        }
    );
}

#[tokio::test]
async fn update_after_remote_delete_returns_conflict_with_deleted_state() {
    let (pool, project_id, token) = setup_test_project().await;

    let steps = [
        (
            "dev_a",
            Mutation::Create {
                data: json!({ "qty": 5 }),
            },
            0,
        ),
        ("dev_a", Mutation::Delete, 1),
    ];
    for (device, mutation, base) in steps {
        let req = PushRequest {
            protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
            operations: vec![make_op(
                OperationId::new(),
                &project_id,
                device,
                "item_del",
                mutation,
                base,
            )],
        };
        let (s, _) = send_push(pool.clone(), Some(&token), &req).await;
        assert_eq!(s, StatusCode::OK);
    }

    let stale_id = OperationId::new();
    let req = PushRequest {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        operations: vec![make_op(
            stale_id,
            &project_id,
            "dev_b",
            "item_del",
            Mutation::Update {
                patch: json!({ "qty": 2 }),
            },
            1,
        )],
    };
    let (s, body) = send_push(pool, Some(&token), &req).await;
    assert_eq!(s, StatusCode::OK);
    let resp: PushResponse = serde_json::from_slice(&body).expect("parse");
    match &resp.outcomes[0] {
        OperationOutcome::Conflict {
            current_version,
            server_deleted,
            ..
        } => {
            assert_eq!(*current_version, 2);
            assert!(*server_deleted);
        }
        other => panic!("expected conflict, got {other:?}"),
    }
}

#[tokio::test]
async fn concurrent_creates_with_same_id_never_silently_overwrite() {
    let (pool, project_id, token) = setup_test_project().await;

    let mut handles = Vec::new();
    for i in 0..20 {
        let pool = pool.clone();
        let project_id = project_id.clone();
        let token = token.clone();
        handles.push(tokio::spawn(async move {
            let req = PushRequest {
                protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
                operations: vec![make_op(
                    OperationId::new(),
                    &project_id,
                    &format!("dev_{i}"),
                    "shared_item",
                    Mutation::Create {
                        data: json!({ "winner": i }),
                    },
                    0,
                )],
            };
            let (status, body) = send_push(pool, Some(&token), &req).await;
            assert_eq!(status, StatusCode::OK);
            let resp: PushResponse = serde_json::from_slice(&body).expect("parse");
            resp.outcomes[0].clone()
        }));
    }

    let mut accepted = 0;
    let mut conflicts = 0;
    for handle in handles {
        match handle.await.expect("join") {
            OperationOutcome::Accepted { .. } => accepted += 1,
            OperationOutcome::Conflict { .. } => conflicts += 1,
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    assert_eq!(accepted, 1, "exactly one concurrent create must win");
    assert_eq!(
        conflicts, 19,
        "all other 19 concurrent creates must conflict"
    );
}

#[tokio::test]
async fn push_enforces_auth_and_project_isolation() {
    let (pool, project_id, token) = setup_test_project().await;
    let op_id = OperationId::new();

    // 1. Missing token -> 401 UNAUTHORIZED
    let req = PushRequest {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        operations: vec![make_op(
            op_id,
            &project_id,
            "dev_1",
            "item_1",
            Mutation::Create {
                data: json!({ "name": "Desk" }),
            },
            0,
        )],
    };
    let (status_unauth, _) = send_push(pool.clone(), None, &req).await;
    assert_eq!(status_unauth, StatusCode::UNAUTHORIZED);

    // 2. Valid token for project_id, but payload targets a different project -> Forbidden
    let other_project = ProjectId::new("proj_other_tenant").expect("other project");
    let cross_req = PushRequest {
        protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
        operations: vec![make_op(
            op_id,
            &other_project,
            "dev_1",
            "item_1",
            Mutation::Create {
                data: json!({ "name": "Hacked" }),
            },
            0,
        )],
    };
    let (status_cross, body_cross) = send_push(pool, Some(&token), &cross_req).await;
    assert_eq!(status_cross, StatusCode::OK);
    let resp: PushResponse = serde_json::from_slice(&body_cross).expect("parse resp");
    assert_eq!(
        resp.outcomes[0],
        OperationOutcome::Rejected {
            operation_id: op_id,
            code: ErrorCode::Forbidden,
            retryable: false,
        }
    );
}
