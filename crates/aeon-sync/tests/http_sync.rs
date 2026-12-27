use aeon_core::{CollectionName, DeviceId, Mutation, ProjectId, RecordId};
use aeon_server::auth::sha256_hex;
use aeon_server::{AppState, build_router, connect_and_migrate};
use aeon_storage::{LocalStore, WriteInput};
use aeon_sync::{HttpSyncTransport, SyncEngine};
use serde_json::json;
use tempfile::NamedTempFile;
use tokio::net::TcpListener;
use uuid::Uuid;

#[tokio::test]
async fn rust_clients_sync_over_real_http_transport() {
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
        .bind("HTTP Transport Test")
        .bind(&token_hash)
        .execute(&pool)
        .await
        .expect("insert project");

    // Spawn real Axum HTTP server on an OS-assigned free port
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind port");
    let addr = listener.local_addr().expect("local addr");
    let server_handle = tokio::spawn(async move {
        let app = build_router(AppState { pool });
        axum::serve(listener, app).await.expect("serve axum");
    });

    let base_url = format!("http://{addr}");
    let project_id = ProjectId::new(project_id_str).expect("project id");
    let collection = CollectionName::new("inventory_items").expect("collection");
    let record_id = RecordId::new("item_http").expect("record id");

    let db_a = NamedTempFile::new().expect("db a");
    let db_b = NamedTempFile::new().expect("db b");
    let store_a = LocalStore::open(db_a.path()).await.expect("open a");
    let store_b = LocalStore::open(db_b.path()).await.expect("open b");

    let engine_a = SyncEngine::new(
        store_a.clone(),
        HttpSyncTransport::new(&base_url, &raw_token),
    );
    let engine_b = SyncEngine::new(
        store_b.clone(),
        HttpSyncTransport::new(&base_url, &raw_token),
    );

    // Client A writes offline and syncs over HTTP
    store_a
        .apply_local_write(WriteInput {
            project_id: project_id.clone(),
            device_id: DeviceId::new("rust_dev_a").expect("dev a"),
            collection: collection.clone(),
            record_id: record_id.clone(),
            mutation: Mutation::Create {
                data: json!({ "name": "Switch 24-Port", "quantity": 3 }),
            },
            schema_version: 1,
        })
        .await
        .expect("write a");

    let rep_a = engine_a.sync_once().await.expect("http sync a");
    assert_eq!(rep_a.pushed_accepted, 1);

    // Client B pulls over HTTP and verifies convergence
    let rep_b = engine_b.sync_once().await.expect("http sync b");
    assert_eq!(rep_b.pulled_changes, 1);

    let rec_b = store_b
        .get_record(&collection, &record_id)
        .await
        .expect("get b")
        .expect("record exists on b");
    assert_eq!(rec_b.version, 1);
    assert_eq!(
        rec_b.data,
        json!({ "name": "Switch 24-Port", "quantity": 3 })
    );

    // Regression test: sequential offline create -> update on the same record must NOT self-conflict
    let seq_rec_id = RecordId::new("item_sequential").expect("seq rec");
    store_a
        .apply_local_write(WriteInput {
            project_id: project_id.clone(),
            device_id: DeviceId::new("device_a").expect("dev a"),
            collection: collection.clone(),
            record_id: seq_rec_id.clone(),
            mutation: Mutation::Create {
                data: json!({ "name": "ThinkPad X1", "quantity": 10 }),
            },
            schema_version: 1,
        })
        .await
        .expect("offline create");

    store_a
        .apply_local_write(WriteInput {
            project_id: project_id.clone(),
            device_id: DeviceId::new("device_a").expect("dev a"),
            collection: collection.clone(),
            record_id: seq_rec_id.clone(),
            mutation: Mutation::Update {
                patch: json!({ "quantity": 8 }),
            },
            schema_version: 1,
        })
        .await
        .expect("offline update");

    let seq_report = engine_a.sync_once().await.expect("sync sequential");
    assert_eq!(seq_report.pushed_accepted, 2);
    assert_eq!(seq_report.pushed_conflicts, 0);

    let seq_rec = store_a
        .get_record(&collection, &seq_rec_id)
        .await
        .expect("get seq")
        .expect("seq exists");
    assert_eq!(seq_rec.version, 2);
    assert_eq!(
        seq_rec.data,
        json!({ "name": "ThinkPad X1", "quantity": 8 })
    );

    // Regression test: offline delete -> recreate on the same record must succeed without resetting version
    store_a
        .apply_local_write(WriteInput {
            project_id: project_id.clone(),
            device_id: DeviceId::new("device_a").expect("dev a"),
            collection: collection.clone(),
            record_id: seq_rec_id.clone(),
            mutation: Mutation::Delete,
            schema_version: 1,
        })
        .await
        .expect("offline delete");

    store_a
        .apply_local_write(WriteInput {
            project_id: project_id.clone(),
            device_id: DeviceId::new("device_a").expect("dev a"),
            collection: collection.clone(),
            record_id: seq_rec_id.clone(),
            mutation: Mutation::Create {
                data: json!({ "name": "ThinkPad X1 Gen 2", "quantity": 20 }),
            },
            schema_version: 1,
        })
        .await
        .expect("offline recreate");

    let del_recreate = engine_a.sync_once().await.expect("sync delete+recreate");
    assert_eq!(del_recreate.pushed_accepted, 2);
    assert_eq!(del_recreate.pushed_conflicts, 0);

    let reborn = store_a
        .get_record(&collection, &seq_rec_id)
        .await
        .expect("get reborn")
        .expect("reborn exists");
    assert_eq!(reborn.version, 4);
    assert_eq!(
        reborn.data,
        json!({ "name": "ThinkPad X1 Gen 2", "quantity": 20 })
    );

    // Regression test: editing a record AFTER a conflict must recover cleanly (not get stuck!)
    engine_b.sync_once().await.expect("sync b to v4");

    // Device A updates to v5 and pushes
    store_a
        .apply_local_write(WriteInput {
            project_id: project_id.clone(),
            device_id: DeviceId::new("device_a").expect("dev a"),
            collection: collection.clone(),
            record_id: seq_rec_id.clone(),
            mutation: Mutation::Update {
                patch: json!({ "quantity": 100 }),
            },
            schema_version: 1,
        })
        .await
        .expect("a update 100");
    let r_a = engine_a.sync_once().await.expect("sync a 100");
    assert_eq!(r_a.pushed_accepted, 1);

    // Device B (still at v4) writes stale edit -> conflict -> reconciles local record to server v5 (qty: 100)
    store_b
        .apply_local_write(WriteInput {
            project_id: project_id.clone(),
            device_id: DeviceId::new("device_b").expect("dev b"),
            collection: collection.clone(),
            record_id: seq_rec_id.clone(),
            mutation: Mutation::Update {
                patch: json!({ "quantity": 5 }),
            },
            schema_version: 1,
        })
        .await
        .expect("b stale update");
    let r_b1 = engine_b.sync_once().await.expect("sync b conflict");
    assert_eq!(r_b1.pushed_conflicts, 1);

    let b_after_conflict = store_b
        .get_record(&collection, &seq_rec_id)
        .await
        .expect("get b after conflict")
        .expect("exists");
    assert_eq!(b_after_conflict.version, 5);
    assert_eq!(b_after_conflict.data["quantity"], 100);

    // Device B edits the same record AGAIN after conflict -> must push and succeed as v6!
    store_b
        .apply_local_write(WriteInput {
            project_id,
            device_id: DeviceId::new("device_b").expect("dev b"),
            collection: collection.clone(),
            record_id: seq_rec_id.clone(),
            mutation: Mutation::Update {
                patch: json!({ "quantity": 95 }),
            },
            schema_version: 1,
        })
        .await
        .expect("b post-conflict update");
    let r_b2 = engine_b.sync_once().await.expect("sync b post-conflict");
    assert_eq!(r_b2.pushed_accepted, 1);
    assert_eq!(r_b2.pushed_conflicts, 0);

    let b_final = store_b
        .get_record(&collection, &seq_rec_id)
        .await
        .expect("get b final")
        .expect("exists");
    assert_eq!(b_final.version, 6);
    assert_eq!(b_final.data["quantity"], 95);

    server_handle.abort();
}
