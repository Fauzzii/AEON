use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use mnemosyne_core::{CollectionName, DeviceId, Mutation, OperationStatus, ProjectId, RecordId};
use mnemosyne_protocol::{PullResponse, PushRequest, PushResponse};
use mnemosyne_server::auth::sha256_hex;
use mnemosyne_server::{AppState, build_router, connect_and_migrate};
use mnemosyne_storage::{LocalStore, WriteInput};
use mnemosyne_sync::{RetryPolicy, SyncEngine, SyncError, SyncTransport};
use serde_json::json;
use sqlx::PgPool;
use tempfile::NamedTempFile;
use tower::ServiceExt;
use uuid::Uuid;

struct FaultyServerTransport {
    pool: PgPool,
    token: String,
    drop_next_push_response: Arc<AtomicBool>,
}

impl SyncTransport for FaultyServerTransport {
    async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
        let app = build_router(AppState {
            pool: self.pool.clone(),
        });
        let body = serde_json::to_vec(&req).expect("serialize push");
        let http_req = Request::builder()
            .method("POST")
            .uri("/v1/sync/push")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", self.token))
            .body(Body::from(body))
            .expect("build push req");

        // Server actually receives and commits the request first!
        let resp = app.oneshot(http_req).await.expect("oneshot push");

        // Fault injection: simulate connection lost AFTER server commit
        if self.drop_next_push_response.swap(false, Ordering::SeqCst) {
            return Err(SyncError::TransientTransport(
                "simulated disconnect after server commit".to_owned(),
            ));
        }

        if resp.status() != StatusCode::OK {
            return Err(SyncError::PermanentTransport {
                code: None,
                message: format!("unexpected status {}", resp.status()),
            });
        }

        let bytes = resp
            .into_body()
            .collect()
            .await
            .expect("collect body")
            .to_bytes();
        let parsed: PushResponse = serde_json::from_slice(&bytes).expect("parse push response");
        Ok(parsed)
    }

    async fn pull(&self, cursor: Option<String>, limit: u32) -> Result<PullResponse, SyncError> {
        let app = build_router(AppState {
            pool: self.pool.clone(),
        });
        let uri = match cursor {
            Some(c) => format!("/v1/sync/pull?cursor={c}&limit={limit}"),
            None => format!("/v1/sync/pull?limit={limit}"),
        };
        let http_req = Request::builder()
            .method("GET")
            .uri(uri)
            .header("authorization", format!("Bearer {}", self.token))
            .body(Body::empty())
            .expect("build pull req");

        let resp = app.oneshot(http_req).await.expect("oneshot pull");
        if resp.status() != StatusCode::OK {
            return Err(SyncError::PermanentTransport {
                code: None,
                message: format!("unexpected status {}", resp.status()),
            });
        }

        let bytes = resp
            .into_body()
            .collect()
            .await
            .expect("collect body")
            .to_bytes();
        let parsed: PullResponse = serde_json::from_slice(&bytes).expect("parse pull response");
        Ok(parsed)
    }
}

async fn setup_project() -> (PgPool, ProjectId, String) {
    dotenvy::dotenv().ok();
    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL must be set (run `docker compose up -d postgres`)");
    let pool = connect_and_migrate(&database_url)
        .await
        .expect("connect and migrate");

    let project_id_str = format!("proj_{}", Uuid::now_v7());
    let raw_token = format!("tok_{}", Uuid::now_v7());
    let token_hash = sha256_hex(raw_token.as_bytes());

    sqlx::query("INSERT INTO projects (project_id, name, api_token_hash) VALUES ($1, $2, $3)")
        .bind(&project_id_str)
        .bind("Sync Fault Test")
        .bind(&token_hash)
        .execute(&pool)
        .await
        .expect("insert project");

    (pool, ProjectId::new(project_id_str).expect("id"), raw_token)
}

#[tokio::test]
async fn recovers_without_duplication_when_server_commits_but_response_is_lost() {
    let (pool, project_id, token) = setup_project().await;
    let tmp = NamedTempFile::new().expect("temp sqlite");
    let store = LocalStore::open(tmp.path()).await.expect("open sqlite");

    store
        .apply_local_write(WriteInput {
            project_id: project_id.clone(),
            device_id: DeviceId::new("dev_1").expect("dev"),
            collection: CollectionName::new("inventory_items").expect("col"),
            record_id: RecordId::new("item_fault").expect("rec"),
            mutation: Mutation::Create {
                data: json!({ "name": "Scanner", "quantity": 12 }),
            },
            schema_version: 1,
        })
        .await
        .expect("local write");

    // Inject fault: first push commits on server, then response drops!
    let drop_flag = Arc::new(AtomicBool::new(true));
    let transport = FaultyServerTransport {
        pool: pool.clone(),
        token,
        drop_next_push_response: drop_flag,
    };

    let engine = SyncEngine::new(store.clone(), transport).with_retry_policy(RetryPolicy {
        max_attempts: 3,
        base_delay: Duration::from_millis(10),
        max_delay: Duration::from_millis(50),
    });

    let report = engine.sync_once().await.expect("sync recovers on retry");
    assert_eq!(report.retries, 1);
    assert_eq!(report.pushed_accepted, 0);
    assert_eq!(report.pushed_already_accepted, 1);

    // Outbox is now synced, and server has strictly 1 change_log row (no duplicate effect!)
    assert_eq!(
        store
            .count_outbox_by_status(OperationStatus::Synced)
            .await
            .expect("synced count"),
        1
    );
    let (change_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM change_log WHERE project_id = $1")
            .bind(project_id.as_str())
            .fetch_one(&pool)
            .await
            .expect("count change_log");
    assert_eq!(change_count, 1);
}

#[tokio::test]
async fn two_clients_exchange_offline_changes_and_converge() {
    let (pool, project_id, token) = setup_project().await;
    let collection = CollectionName::new("inventory_items").expect("col");
    let record_id = RecordId::new("item_shared").expect("rec");

    let db_a = NamedTempFile::new().expect("db a");
    let db_b = NamedTempFile::new().expect("db b");
    let store_a = LocalStore::open(db_a.path()).await.expect("open a");
    let store_b = LocalStore::open(db_b.path()).await.expect("open b");

    let engine_a = SyncEngine::new(
        store_a.clone(),
        FaultyServerTransport {
            pool: pool.clone(),
            token: token.clone(),
            drop_next_push_response: Arc::new(AtomicBool::new(false)),
        },
    );
    let engine_b = SyncEngine::new(
        store_b.clone(),
        FaultyServerTransport {
            pool,
            token,
            drop_next_push_response: Arc::new(AtomicBool::new(false)),
        },
    );

    // 1. Client A creates item offline and syncs
    store_a
        .apply_local_write(WriteInput {
            project_id: project_id.clone(),
            device_id: DeviceId::new("device_a").expect("dev a"),
            collection: collection.clone(),
            record_id: record_id.clone(),
            mutation: Mutation::Create {
                data: json!({ "name": "Barcode Printer", "quantity": 10 }),
            },
            schema_version: 1,
        })
        .await
        .expect("a create");

    let rep_a1 = engine_a.sync_once().await.expect("sync a1");
    assert_eq!(rep_a1.pushed_accepted, 1);

    // 2. Client B syncs -> receives Client A's item
    let rep_b1 = engine_b.sync_once().await.expect("sync b1");
    assert_eq!(rep_b1.pulled_changes, 1);

    let b_rec = store_b
        .get_record(&collection, &record_id)
        .await
        .expect("get b")
        .expect("b has item");
    assert_eq!(b_rec.version, 1);
    assert_eq!(
        b_rec.data,
        json!({ "name": "Barcode Printer", "quantity": 10 })
    );

    // 3. Client B updates quantity offline -> syncs to server
    store_b
        .apply_local_write(WriteInput {
            project_id,
            device_id: DeviceId::new("device_b").expect("dev b"),
            collection: collection.clone(),
            record_id: record_id.clone(),
            mutation: Mutation::Update {
                patch: json!({ "quantity": 6 }),
            },
            schema_version: 1,
        })
        .await
        .expect("b update");

    let rep_b2 = engine_b.sync_once().await.expect("sync b2");
    assert_eq!(rep_b2.pushed_accepted, 1);

    // 4. Client A syncs -> converges to Client B's update (version 2, quantity 6)
    let rep_a2 = engine_a.sync_once().await.expect("sync a2");
    assert_eq!(rep_a2.pulled_changes, 1);

    let a_rec = store_a
        .get_record(&collection, &record_id)
        .await
        .expect("get a")
        .expect("a has item");
    assert_eq!(a_rec.version, 2);
    assert_eq!(
        a_rec.data,
        json!({ "name": "Barcode Printer", "quantity": 6 })
    );
}
