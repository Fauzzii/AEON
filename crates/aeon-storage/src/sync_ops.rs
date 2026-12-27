use aeon_core::OperationStatus;
use aeon_protocol::{ChangeRecord, OperationOutcome};
use chrono::Utc;

use crate::error::StorageError;
use crate::sqlite::LocalStore;

const LAST_CURSOR_KEY: &str = "last_cursor";

impl LocalStore {
    pub async fn get_cursor(&self) -> Result<Option<String>, StorageError> {
        let row: Option<(String,)> = sqlx::query_as("SELECT value FROM sync_state WHERE key = ?")
            .bind(LAST_CURSOR_KEY)
            .fetch_optional(self.pool())
            .await?;
        Ok(row.map(|(v,)| v))
    }

    /// Applies a page of server changes and advances the durable cursor in one atomic SQLite transaction.
    pub async fn apply_pull_page(
        &self,
        changes: &[ChangeRecord],
        next_cursor: &str,
    ) -> Result<(), StorageError> {
        let now_str = Utc::now().to_rfc3339();
        let mut tx = self.pool().begin().await?;

        for change in changes {
            // Do not overwrite local_records if there are still unsent local mutations
            // queued for this record.
            let (pending_count,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM outbox_operations
                 WHERE status = 'pending' AND collection = ? AND record_id = ?",
            )
            .bind(change.collection.as_str())
            .bind(change.record_id.as_str())
            .fetch_one(&mut *tx)
            .await?;

            if pending_count > 0 {
                continue;
            }

            let is_deleted = change
                .payload
                .get("_deleted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            if is_deleted {
                sqlx::query(
                    "INSERT INTO local_records (collection, record_id, version, data, deleted_at, updated_at)
                     VALUES (?, ?, ?, '{}', ?, ?)
                     ON CONFLICT(collection, record_id)
                     DO UPDATE SET version = excluded.version, deleted_at = excluded.deleted_at, updated_at = excluded.updated_at",
                )
                .bind(change.collection.as_str())
                .bind(change.record_id.as_str())
                .bind(change.result_version as i64)
                .bind(&now_str)
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;
            } else {
                let data_json = serde_json::to_string(&change.payload)?;
                sqlx::query(
                    "INSERT INTO local_records (collection, record_id, version, data, deleted_at, updated_at)
                     VALUES (?, ?, ?, ?, NULL, ?)
                     ON CONFLICT(collection, record_id)
                     DO UPDATE SET version = excluded.version, data = excluded.data, deleted_at = NULL, updated_at = excluded.updated_at",
                )
                .bind(change.collection.as_str())
                .bind(change.record_id.as_str())
                .bind(change.result_version as i64)
                .bind(&data_json)
                .bind(&now_str)
                .execute(&mut *tx)
                .await?;
            }
        }

        sqlx::query(
            "INSERT INTO sync_state (key, value, updated_at)
             VALUES (?, ?, ?)
             ON CONFLICT(key)
             DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(LAST_CURSOR_KEY)
        .bind(next_cursor)
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }

    /// Updates local outbox statuses and accepted record versions atomically from server push outcomes.
    pub async fn record_push_outcomes(
        &self,
        outcomes: &[OperationOutcome],
    ) -> Result<(), StorageError> {
        let mut tx = self.pool().begin().await?;

        for outcome in outcomes {
            match outcome {
                OperationOutcome::Accepted {
                    operation_id,
                    result_version,
                    ..
                }
                | OperationOutcome::AlreadyAccepted {
                    operation_id,
                    result_version,
                    ..
                } => {
                    let op_id_str = operation_id.to_string();
                    let target: Option<(String, String)> = sqlx::query_as(
                        "SELECT collection, record_id FROM outbox_operations WHERE operation_id = ?",
                    )
                    .bind(&op_id_str)
                    .fetch_optional(&mut *tx)
                    .await?;

                    sqlx::query("UPDATE outbox_operations SET status = ? WHERE operation_id = ?")
                        .bind(OperationStatus::Synced.as_str())
                        .bind(&op_id_str)
                        .execute(&mut *tx)
                        .await?;

                    if let Some((collection, record_id)) = target {
                        sqlx::query(
                            "UPDATE local_records
                             SET version = MAX(version, ?)
                             WHERE collection = ? AND record_id = ?",
                        )
                        .bind(*result_version as i64)
                        .bind(&collection)
                        .bind(&record_id)
                        .execute(&mut *tx)
                        .await?;

                        // Rebase the next pending operation for this record onto the server's
                        // new result_version so sequential offline edits never self-conflict.
                        sqlx::query(
                            "UPDATE outbox_operations
                             SET base_version = MAX(base_version, ?)
                             WHERE client_sequence = (
                                 SELECT MIN(client_sequence)
                                 FROM outbox_operations
                                 WHERE status = 'pending'
                                   AND collection = ?
                                   AND record_id = ?
                             )",
                        )
                        .bind(*result_version as i64)
                        .bind(&collection)
                        .bind(&record_id)
                        .execute(&mut *tx)
                        .await?;
                    }
                }
                OperationOutcome::Conflict {
                    operation_id,
                    current_version,
                    server_data,
                    server_deleted,
                    ..
                } => {
                    let op_id_str = operation_id.to_string();
                    let target: Option<(String, String)> = sqlx::query_as(
                        "SELECT collection, record_id FROM outbox_operations WHERE operation_id = ?",
                    )
                    .bind(&op_id_str)
                    .fetch_optional(&mut *tx)
                    .await?;

                    sqlx::query("UPDATE outbox_operations SET status = ? WHERE operation_id = ?")
                        .bind(OperationStatus::Conflict.as_str())
                        .bind(&op_id_str)
                        .execute(&mut *tx)
                        .await?;

                    if let Some((collection, record_id)) = target {
                        // Mark any remaining queued pending operations for this record as conflict
                        // so subsequent fresh edits after reconciliation are not blocked.
                        sqlx::query(
                            "UPDATE outbox_operations
                             SET status = ?
                             WHERE status = 'pending' AND collection = ? AND record_id = ?",
                        )
                        .bind(OperationStatus::Conflict.as_str())
                        .bind(&collection)
                        .bind(&record_id)
                        .execute(&mut *tx)
                        .await?;

                        if let Some(data) = server_data {
                            let now_str = Utc::now().to_rfc3339();
                            let deleted_at = if *server_deleted {
                                Some(now_str.as_str())
                            } else {
                                None
                            };
                            let data_json = serde_json::to_string(data)?;
                            sqlx::query(
                                "INSERT INTO local_records (collection, record_id, version, data, deleted_at, updated_at)
                                 VALUES (?, ?, ?, ?, ?, ?)
                                 ON CONFLICT(collection, record_id)
                                 DO UPDATE SET version = excluded.version, data = excluded.data, deleted_at = excluded.deleted_at, updated_at = excluded.updated_at",
                            )
                            .bind(&collection)
                            .bind(&record_id)
                            .bind(*current_version as i64)
                            .bind(&data_json)
                            .bind(deleted_at)
                            .bind(&now_str)
                            .execute(&mut *tx)
                            .await?;
                        }
                    }
                }
                OperationOutcome::Rejected { operation_id, .. } => {
                    sqlx::query("UPDATE outbox_operations SET status = ? WHERE operation_id = ?")
                        .bind(OperationStatus::Rejected.as_str())
                        .bind(operation_id.to_string())
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }

        tx.commit().await?;
        Ok(())
    }

    pub async fn count_outbox_by_status(
        &self,
        status: OperationStatus,
    ) -> Result<u64, StorageError> {
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM outbox_operations WHERE status = ?")
                .bind(status.as_str())
                .fetch_one(self.pool())
                .await?;
        Ok(count as u64)
    }
}

#[cfg(test)]
mod tests {
    use aeon_core::{CollectionName, DeviceId, Mutation, ProjectId, RecordId};
    use aeon_protocol::ErrorCode;
    use serde_json::json;
    use tempfile::NamedTempFile;

    use super::*;
    use crate::local_ops::WriteInput;

    #[tokio::test]
    async fn apply_pull_page_commits_records_and_cursor_across_restart() {
        let tmp = NamedTempFile::new().expect("temp db");
        let db_path = tmp.path().to_path_buf();
        let collection = CollectionName::new("inventory_items").expect("collection");
        let rec1 = RecordId::new("item_1").expect("rec1");
        let rec2 = RecordId::new("item_2").expect("rec2");

        let changes = vec![
            ChangeRecord {
                change_id: "change_1".to_owned(),
                server_sequence: 1,
                collection: collection.clone(),
                record_id: rec1.clone(),
                result_version: 2,
                payload: json!({ "name": "Monitor", "quantity": 4 }),
            },
            ChangeRecord {
                change_id: "change_2".to_owned(),
                server_sequence: 2,
                collection: collection.clone(),
                record_id: rec2.clone(),
                result_version: 3,
                payload: json!({ "_deleted": true }),
            },
        ];

        {
            let store = LocalStore::open(&db_path).await.expect("open 1");
            assert_eq!(store.get_cursor().await.expect("cursor"), None);
            store
                .apply_pull_page(&changes, "cursor_seq_2")
                .await
                .expect("apply pull");
            store.close().await;
        }

        // Reopen DB to verify durability
        let store = LocalStore::open(&db_path).await.expect("open 2");
        assert_eq!(
            store.get_cursor().await.expect("cursor"),
            Some("cursor_seq_2".to_owned())
        );

        let r1 = store
            .get_record(&collection, &rec1)
            .await
            .expect("get r1")
            .expect("r1 exists");
        assert_eq!(r1.version, 2);
        assert_eq!(r1.data, json!({ "name": "Monitor", "quantity": 4 }));
        assert!(r1.deleted_at.is_none());

        let r2 = store
            .get_record(&collection, &rec2)
            .await
            .expect("get r2")
            .expect("r2 exists");
        assert_eq!(r2.version, 3);
        assert!(r2.deleted_at.is_some());
    }

    #[tokio::test]
    async fn record_push_outcomes_updates_statuses_and_local_version() {
        let tmp = NamedTempFile::new().expect("temp db");
        let store = LocalStore::open(tmp.path()).await.expect("open");

        let project_id = ProjectId::new("proj_1").expect("proj");
        let device_id = DeviceId::new("dev_1").expect("dev");
        let collection = CollectionName::new("inventory_items").expect("col");

        let rec_ok = RecordId::new("item_ok").expect("rec ok");
        let rec_conflict = RecordId::new("item_conflict").expect("rec conflict");
        let rec_reject = RecordId::new("item_reject").expect("rec reject");

        let op_ok = store
            .apply_local_write(WriteInput {
                project_id: project_id.clone(),
                device_id: device_id.clone(),
                collection: collection.clone(),
                record_id: rec_ok.clone(),
                mutation: Mutation::Create {
                    data: json!({ "name": "Cable" }),
                },
                schema_version: 1,
            })
            .await
            .expect("write ok");

        let op_conflict = store
            .apply_local_write(WriteInput {
                project_id: project_id.clone(),
                device_id: device_id.clone(),
                collection: collection.clone(),
                record_id: rec_conflict,
                mutation: Mutation::Create {
                    data: json!({ "name": "Dock" }),
                },
                schema_version: 1,
            })
            .await
            .expect("write conflict");

        let op_reject = store
            .apply_local_write(WriteInput {
                project_id,
                device_id,
                collection: collection.clone(),
                record_id: rec_reject,
                mutation: Mutation::Create {
                    data: json!({ "name": "Bad" }),
                },
                schema_version: 1,
            })
            .await
            .expect("write reject");

        store
            .record_push_outcomes(&[
                OperationOutcome::Accepted {
                    operation_id: op_ok.envelope.operation_id,
                    server_sequence: 10,
                    result_version: 1,
                },
                OperationOutcome::Conflict {
                    operation_id: op_conflict.envelope.operation_id,
                    code: ErrorCode::StaleBaseVersion,
                    current_version: 5,
                    server_data: None,
                    server_deleted: false,
                },
                OperationOutcome::Rejected {
                    operation_id: op_reject.envelope.operation_id,
                    code: ErrorCode::ValidationFailed,
                    retryable: false,
                },
            ])
            .await
            .expect("record outcomes");

        assert_eq!(
            store
                .count_outbox_by_status(OperationStatus::Pending)
                .await
                .expect("pending"),
            0
        );
        assert_eq!(
            store
                .count_outbox_by_status(OperationStatus::Synced)
                .await
                .expect("synced"),
            1
        );
        assert_eq!(
            store
                .count_outbox_by_status(OperationStatus::Conflict)
                .await
                .expect("conflict"),
            1
        );
        assert_eq!(
            store
                .count_outbox_by_status(OperationStatus::Rejected)
                .await
                .expect("rejected"),
            1
        );

        let updated_rec = store
            .get_record(&collection, &rec_ok)
            .await
            .expect("get")
            .expect("exists");
        assert_eq!(updated_rec.version, 1);
    }
}
