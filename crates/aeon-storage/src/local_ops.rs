use aeon_core::{
    CollectionName, CoreError, DeviceId, Mutation, OperationEnvelope, OperationId, OperationStatus,
    ProjectId, RecordId,
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::Row;
use uuid::Uuid;

use crate::error::StorageError;
use crate::sqlite::LocalStore;

#[derive(Debug, Clone, PartialEq)]
pub struct LocalRecord {
    pub collection: String,
    pub record_id: String,
    pub version: u64,
    pub data: Value,
    pub deleted_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutboxEntry {
    pub client_sequence: u64,
    pub envelope: OperationEnvelope,
    pub status: OperationStatus,
}

#[derive(Debug, Clone)]
pub struct WriteInput {
    pub project_id: ProjectId,
    pub device_id: DeviceId,
    pub collection: CollectionName,
    pub record_id: RecordId,
    pub mutation: Mutation,
    pub schema_version: u32,
}

impl LocalStore {
    /// Applies a local mutation and appends its outbox operation in a single atomic SQLite transaction.
    pub async fn apply_local_write(&self, input: WriteInput) -> Result<OutboxEntry, StorageError> {
        if input.schema_version == 0 {
            return Err(CoreError::InvalidSchemaVersion(0).into());
        }
        input.mutation.validate()?;

        let now = Utc::now();
        let now_str = now.to_rfc3339();

        let mut tx = self.pool().begin().await?;

        let existing: Option<(i64, String, Option<String>)> = sqlx::query_as(
            "SELECT version, data, deleted_at FROM local_records WHERE collection = ? AND record_id = ?",
        )
        .bind(input.collection.as_str())
        .bind(input.record_id.as_str())
        .fetch_optional(&mut *tx)
        .await?;

        let base_version: u64 = match &input.mutation {
            Mutation::Create { data } => {
                if let Some((_, _, None)) = existing {
                    return Err(StorageError::RecordAlreadyExists {
                        collection: input.collection.to_string(),
                        record_id: input.record_id.to_string(),
                    });
                }
                let data_json = serde_json::to_string(data)?;
                sqlx::query(
                    "INSERT OR REPLACE INTO local_records (collection, record_id, version, data, deleted_at, updated_at)
                     VALUES (?, ?, 0, ?, NULL, ?)",
                )
                .bind(input.collection.as_str())
                .bind(input.record_id.as_str())
                .bind(&data_json)
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;
                0
            }
            Mutation::Update { patch } => {
                let (version, existing_json, deleted_at) =
                    existing.ok_or_else(|| StorageError::RecordNotFound {
                        collection: input.collection.to_string(),
                        record_id: input.record_id.to_string(),
                    })?;
                if deleted_at.is_some() {
                    return Err(StorageError::RecordNotFound {
                        collection: input.collection.to_string(),
                        record_id: input.record_id.to_string(),
                    });
                }

                let existing_val: Value = serde_json::from_str(&existing_json)?;
                let merged = merge_json(existing_val, patch.clone());
                let merged_json = serde_json::to_string(&merged)?;

                sqlx::query(
                    "UPDATE local_records SET data = ?, updated_at = ? WHERE collection = ? AND record_id = ?",
                )
                .bind(&merged_json)
                .bind(&now_str)
                .bind(input.collection.as_str())
                .bind(input.record_id.as_str())
                .execute(&mut *tx)
                .await?;
                version as u64
            }
            Mutation::Delete => {
                let (version, _, deleted_at) =
                    existing.ok_or_else(|| StorageError::RecordNotFound {
                        collection: input.collection.to_string(),
                        record_id: input.record_id.to_string(),
                    })?;
                if deleted_at.is_some() {
                    return Err(StorageError::RecordNotFound {
                        collection: input.collection.to_string(),
                        record_id: input.record_id.to_string(),
                    });
                }

                sqlx::query(
                    "UPDATE local_records SET deleted_at = ?, updated_at = ? WHERE collection = ? AND record_id = ?",
                )
                .bind(&now_str)
                .bind(&now_str)
                .bind(input.collection.as_str())
                .bind(input.record_id.as_str())
                .execute(&mut *tx)
                .await?;
                version as u64
            }
        };

        let operation_id = OperationId::new();
        let status = OperationStatus::Pending;
        let mutation_json = serde_json::to_string(&input.mutation)?;

        let insert_res = sqlx::query(
            "INSERT INTO outbox_operations
             (operation_id, project_id, device_id, collection, record_id, mutation_json, base_version, schema_version, status, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(operation_id.to_string())
        .bind(input.project_id.as_str())
        .bind(input.device_id.as_str())
        .bind(input.collection.as_str())
        .bind(input.record_id.as_str())
        .bind(&mutation_json)
        .bind(base_version as i64)
        .bind(i64::from(input.schema_version))
        .bind(status.as_str())
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;

        let client_sequence = insert_res.last_insert_rowid() as u64;

        tx.commit().await?;

        let envelope = OperationEnvelope {
            operation_id,
            project_id: input.project_id,
            device_id: input.device_id,
            client_sequence,
            collection: input.collection,
            record_id: input.record_id,
            mutation: input.mutation,
            base_version,
            schema_version: input.schema_version,
            created_at: now,
        };

        Ok(OutboxEntry {
            client_sequence,
            envelope,
            status,
        })
    }

    pub async fn get_record(
        &self,
        collection: &CollectionName,
        record_id: &RecordId,
    ) -> Result<Option<LocalRecord>, StorageError> {
        let row = sqlx::query(
            "SELECT collection, record_id, version, data, deleted_at, updated_at
             FROM local_records WHERE collection = ? AND record_id = ?",
        )
        .bind(collection.as_str())
        .bind(record_id.as_str())
        .fetch_optional(self.pool())
        .await?;

        match row {
            None => Ok(None),
            Some(row) => {
                let data_str: String = row.try_get("data")?;
                let version: i64 = row.try_get("version")?;
                Ok(Some(LocalRecord {
                    collection: row.try_get("collection")?,
                    record_id: row.try_get("record_id")?,
                    version: version as u64,
                    data: serde_json::from_str(&data_str)?,
                    deleted_at: row.try_get("deleted_at")?,
                    updated_at: row.try_get("updated_at")?,
                }))
            }
        }
    }

    /// Lists outbox operations with the given status (e.g. `Conflict` or `Rejected`) so
    /// applications can show the user which local edits lost to the server.
    pub async fn list_outbox_by_status(
        &self,
        status: OperationStatus,
        limit: i64,
    ) -> Result<Vec<OutboxEntry>, StorageError> {
        let rows = sqlx::query(
            "SELECT client_sequence, operation_id, project_id, device_id, collection, record_id,
                    mutation_json, base_version, schema_version, status, created_at
             FROM outbox_operations
             WHERE status = ?
             ORDER BY client_sequence ASC
             LIMIT ?",
        )
        .bind(status.as_str())
        .bind(limit)
        .fetch_all(self.pool())
        .await?;

        Self::decode_outbox_rows(rows)
    }

    pub async fn list_pending_outbox(&self, limit: i64) -> Result<Vec<OutboxEntry>, StorageError> {
        let rows = sqlx::query(
            "SELECT client_sequence, operation_id, project_id, device_id, collection, record_id,
                    mutation_json, base_version, schema_version, status, created_at
             FROM outbox_operations
             WHERE status = 'pending'
             ORDER BY client_sequence ASC
             LIMIT ?",
        )
        .bind(limit)
        .fetch_all(self.pool())
        .await?;

        Self::decode_outbox_rows(rows)
    }

    /// Lists at most one pending operation per `(collection, record_id)` (the earliest queued).
    pub async fn list_pushable_outbox(&self, limit: i64) -> Result<Vec<OutboxEntry>, StorageError> {
        let rows = sqlx::query(
            "SELECT o.client_sequence, o.operation_id, o.project_id, o.device_id, o.collection, o.record_id,
                    o.mutation_json, o.base_version, o.schema_version, o.status, o.created_at
             FROM outbox_operations o
             WHERE o.status = 'pending'
               AND o.client_sequence = (
                   SELECT MIN(p.client_sequence)
                   FROM outbox_operations p
                   WHERE p.status = 'pending'
                     AND p.collection = o.collection
                     AND p.record_id = o.record_id
               )
             ORDER BY o.client_sequence ASC
             LIMIT ?",
        )
        .bind(limit)
        .fetch_all(self.pool())
        .await?;

        Self::decode_outbox_rows(rows)
    }

    fn decode_outbox_rows(
        rows: Vec<sqlx::sqlite::SqliteRow>,
    ) -> Result<Vec<OutboxEntry>, StorageError> {
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            let client_sequence: i64 = row.try_get("client_sequence")?;
            let op_id_str: String = row.try_get("operation_id")?;
            let uuid = Uuid::parse_str(&op_id_str)
                .map_err(|e| StorageError::CorruptData(format!("invalid operation_id: {e}")))?;

            let project_id = ProjectId::new(row.try_get::<String, _>("project_id")?)?;
            let device_id = DeviceId::new(row.try_get::<String, _>("device_id")?)?;
            let collection = CollectionName::new(row.try_get::<String, _>("collection")?)?;
            let record_id = RecordId::new(row.try_get::<String, _>("record_id")?)?;

            let mutation_json: String = row.try_get("mutation_json")?;
            let mutation: Mutation = serde_json::from_str(&mutation_json)?;

            let base_version: i64 = row.try_get("base_version")?;
            let schema_version: i64 = row.try_get("schema_version")?;
            let created_at_str: String = row.try_get("created_at")?;
            let created_at = DateTime::parse_from_rfc3339(&created_at_str)
                .map_err(|e| StorageError::CorruptData(format!("invalid created_at: {e}")))?
                .with_timezone(&Utc);

            entries.push(OutboxEntry {
                client_sequence: client_sequence as u64,
                envelope: OperationEnvelope {
                    operation_id: OperationId::from_uuid(uuid),
                    project_id,
                    device_id,
                    client_sequence: client_sequence as u64,
                    collection,
                    record_id,
                    mutation,
                    base_version: base_version as u64,
                    schema_version: schema_version as u32,
                    created_at,
                },
                status: OperationStatus::Pending,
            });
        }

        Ok(entries)
    }
}

fn merge_json(base: Value, patch: Value) -> Value {
    match (base, patch) {
        (Value::Object(mut base_map), Value::Object(patch_map)) => {
            for (k, v) in patch_map {
                base_map.insert(k, v);
            }
            Value::Object(base_map)
        }
        (_, other) => other,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tempfile::NamedTempFile;

    use super::*;

    fn ids() -> (ProjectId, DeviceId, CollectionName, RecordId) {
        (
            ProjectId::new("proj_1").expect("project"),
            DeviceId::new("dev_1").expect("device"),
            CollectionName::new("inventory_items").expect("collection"),
            RecordId::new("item_1").expect("record"),
        )
    }

    #[tokio::test]
    async fn local_create_update_delete_and_outbox_are_atomic() {
        let tmp = NamedTempFile::new().expect("temp file");
        let store = LocalStore::open(tmp.path()).await.expect("open");
        let (project_id, device_id, collection, record_id) = ids();

        // 1. Create
        let created = store
            .apply_local_write(WriteInput {
                project_id: project_id.clone(),
                device_id: device_id.clone(),
                collection: collection.clone(),
                record_id: record_id.clone(),
                mutation: Mutation::Create {
                    data: json!({ "name": "Keyboard", "quantity": 10 }),
                },
                schema_version: 1,
            })
            .await
            .expect("create record");
        assert_eq!(created.client_sequence, 1);

        // 2. Update (patch merges into existing object)
        let updated = store
            .apply_local_write(WriteInput {
                project_id: project_id.clone(),
                device_id: device_id.clone(),
                collection: collection.clone(),
                record_id: record_id.clone(),
                mutation: Mutation::Update {
                    patch: json!({ "quantity": 7 }),
                },
                schema_version: 1,
            })
            .await
            .expect("update record");
        assert_eq!(updated.client_sequence, 2);

        let rec = store
            .get_record(&collection, &record_id)
            .await
            .expect("get")
            .expect("record exists");
        assert_eq!(rec.data, json!({ "name": "Keyboard", "quantity": 7 }));
        assert!(rec.deleted_at.is_none());

        // 3. Delete (soft delete)
        store
            .apply_local_write(WriteInput {
                project_id,
                device_id,
                collection: collection.clone(),
                record_id: record_id.clone(),
                mutation: Mutation::Delete,
                schema_version: 1,
            })
            .await
            .expect("delete record");

        let deleted_rec = store
            .get_record(&collection, &record_id)
            .await
            .expect("get")
            .expect("soft-deleted record remains");
        assert!(deleted_rec.deleted_at.is_some());

        let pending = store.list_pending_outbox(10).await.expect("list outbox");
        assert_eq!(pending.len(), 3);
        assert_eq!(pending[0].client_sequence, 1);
        assert_eq!(pending[1].client_sequence, 2);
        assert_eq!(pending[2].client_sequence, 3);
    }

    #[tokio::test]
    async fn failed_write_leaves_neither_record_nor_outbox_entry() {
        let tmp = NamedTempFile::new().expect("temp file");
        let store = LocalStore::open(tmp.path()).await.expect("open");
        let (project_id, device_id, collection, record_id) = ids();

        // Updating a non-existent record must fail and insert 0 outbox entries.
        let err = store
            .apply_local_write(WriteInput {
                project_id,
                device_id,
                collection: collection.clone(),
                record_id: record_id.clone(),
                mutation: Mutation::Update {
                    patch: json!({ "quantity": 5 }),
                },
                schema_version: 1,
            })
            .await;
        assert!(matches!(err, Err(StorageError::RecordNotFound { .. })));

        assert!(
            store
                .get_record(&collection, &record_id)
                .await
                .expect("get")
                .is_none()
        );
        assert!(
            store
                .list_pending_outbox(10)
                .await
                .expect("outbox")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn committed_write_and_outbox_survive_process_restart() {
        let tmp = NamedTempFile::new().expect("temp file");
        let db_path = tmp.path().to_path_buf();
        let (project_id, device_id, collection, record_id) = ids();

        // Session 1: write offline, then close store (simulates app restart)
        let op_id = {
            let store = LocalStore::open(&db_path).await.expect("open session 1");
            let entry = store
                .apply_local_write(WriteInput {
                    project_id,
                    device_id,
                    collection: collection.clone(),
                    record_id: record_id.clone(),
                    mutation: Mutation::Create {
                        data: json!({ "name": "Mouse", "quantity": 25 }),
                    },
                    schema_version: 1,
                })
                .await
                .expect("write in session 1");
            let id = entry.envelope.operation_id;
            store.close().await;
            id
        };

        // Session 2: reopen the same SQLite file and verify durability
        let store = LocalStore::open(&db_path).await.expect("open session 2");
        let rec = store
            .get_record(&collection, &record_id)
            .await
            .expect("get")
            .expect("record survived restart");
        assert_eq!(rec.data, json!({ "name": "Mouse", "quantity": 25 }));

        let pending = store.list_pending_outbox(10).await.expect("list outbox");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].envelope.operation_id, op_id);
        store.close().await;
    }
}
