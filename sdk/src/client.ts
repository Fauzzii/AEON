import { getRandomValues } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { WsAutoSyncController } from "./realtime.js";
import type {
    AutoSyncOptions,
    ChangeRecord,
    JsonObject,
    LocalRecord,
    AeonClientOptions,
    Mutation,
    OperationEnvelope,
    OperationOutcome,
    PullResponse,
    PushResponse,
    SyncReport,
} from "./types.js";

const PROTOCOL_VERSION = "0.1";
const LAST_CURSOR_KEY = "last_cursor";
const MAX_IDENTIFIER_LEN = 256;
const MAX_BATCH_BYTES = 1_500_000;

function isValidId(value: string): boolean {
    return (
        value.length > 0 &&
        value === value.trim() &&
        !value.includes("\0") &&
        !/\p{Surrogate}/u.test(value) &&
        [...value].length <= MAX_IDENTIFIER_LEN
    );
}

function assertValidId(name: string, value: string): void {
    if (!isValidId(value)) {
        throw new Error(
            `Invalid ${name}: must be non-empty, trimmed, and at most ${MAX_IDENTIFIER_LEN} characters`,
        );
    }
}

function validateMutationPayload(mutation: Mutation): void {
    if (mutation.type === "delete") return;
    const payload = mutation.type === "create" ? mutation.data : mutation.patch;
    if (!payload || typeof payload !== "object" || Array.isArray(payload)) {
        throw new Error("Mutation payload must be a JSON object");
    }
    if ("_deleted" in payload) {
        throw new Error("Top-level key `_deleted` is reserved");
    }
    const serialized = JSON.stringify(payload, (key, value) => {
        if (key.includes("\0") || (typeof value === "string" && value.includes("\0"))) {
            throw new Error("NUL character (\\u0000) is not supported");
        }
        if (/\p{Surrogate}/u.test(key) || (typeof value === "string" && /\p{Surrogate}/u.test(value))) {
            throw new Error("Invalid Unicode (lone surrogate)");
        }
        return value;
    });
    if (Buffer.byteLength(serialized) > MAX_BATCH_BYTES) {
        throw new Error(`Mutation payload exceeds ${MAX_BATCH_BYTES} byte limit`);
    }
}

function generateUuidV7(): string {
    const bytes = new Uint8Array(16);
    getRandomValues(bytes);
    const now = BigInt(Date.now());
    bytes[0] = Number((now >> 40n) & 0xffn);
    bytes[1] = Number((now >> 32n) & 0xffn);
    bytes[2] = Number((now >> 24n) & 0xffn);
    bytes[3] = Number((now >> 16n) & 0xffn);
    bytes[4] = Number((now >> 8n) & 0xffn);
    bytes[5] = Number(now & 0xffn);
    bytes[6] = (bytes[6] & 0x0f) | 0x70;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export class AeonClient {
    private readonly db: DatabaseSync;
    private readonly serverUrl: string;
    private readonly projectId: string;
    private readonly deviceId: string;
    private readonly token: string;
    private readonly schemaVersion: number;
    private autoSync: WsAutoSyncController | null = null;

    constructor(options: AeonClientOptions) {
        assertValidId("projectId", options.projectId);
        assertValidId("deviceId", options.deviceId);
        this.serverUrl = options.serverUrl.replace(/\/+$/, "");
        this.projectId = options.projectId;
        this.deviceId = options.deviceId;
        this.token = options.token;
        this.schemaVersion = options.schemaVersion ?? 1;

        this.db = new DatabaseSync(options.dbPath);
        this.db.exec(`
      PRAGMA journal_mode = WAL;
      PRAGMA synchronous = FULL;
      PRAGMA busy_timeout = 5000;

      CREATE TABLE IF NOT EXISTS local_records (
        collection TEXT NOT NULL,
        record_id TEXT NOT NULL,
        version INTEGER NOT NULL DEFAULT 0,
        data TEXT NOT NULL,
        deleted_at TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (collection, record_id)
      );

      CREATE TABLE IF NOT EXISTS outbox_operations (
        client_sequence INTEGER PRIMARY KEY AUTOINCREMENT,
        operation_id TEXT NOT NULL UNIQUE,
        project_id TEXT NOT NULL,
        device_id TEXT NOT NULL,
        collection TEXT NOT NULL,
        record_id TEXT NOT NULL,
        mutation_json TEXT NOT NULL,
        base_version INTEGER NOT NULL,
        schema_version INTEGER NOT NULL,
        status TEXT NOT NULL,
        created_at TEXT NOT NULL
      );

      CREATE INDEX IF NOT EXISTS idx_outbox_status_seq
        ON outbox_operations (status, client_sequence);

      CREATE TABLE IF NOT EXISTS sync_state (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL,
        updated_at TEXT NOT NULL
      );
    `);
    }

    create(collection: string, recordId: string, data: JsonObject): string {
        return this.applyLocalWrite(collection, recordId, { type: "create", data });
    }

    update(collection: string, recordId: string, patch: JsonObject): string {
        return this.applyLocalWrite(collection, recordId, { type: "update", patch });
    }

    delete(collection: string, recordId: string): string {
        return this.applyLocalWrite(collection, recordId, { type: "delete" });
    }

    get<T = JsonObject>(collection: string, recordId: string): LocalRecord<T> | null {
        const row = this.db
            .prepare(
                `SELECT collection, record_id, version, data, deleted_at, updated_at
         FROM local_records WHERE collection = ? AND record_id = ?`,
            )
            .get(collection, recordId) as
            | {
                collection: string;
                record_id: string;
                version: number;
                data: string;
                deleted_at: string | null;
                updated_at: string;
            }
            | undefined;

        if (!row) return null;
        return {
            collection: row.collection,
            recordId: row.record_id,
            version: Number(row.version),
            data: JSON.parse(row.data) as T,
            deletedAt: row.deleted_at,
            updatedAt: row.updated_at,
        };
    }

    list<T = JsonObject>(collection: string): LocalRecord<T>[] {
        const rows = this.db
            .prepare(
                `SELECT collection, record_id, version, data, deleted_at, updated_at
         FROM local_records
         WHERE collection = ? AND deleted_at IS NULL
         ORDER BY record_id ASC`,
            )
            .all(collection) as Array<{
                collection: string;
                record_id: string;
                version: number;
                data: string;
                deleted_at: string | null;
                updated_at: string;
            }>;

        return rows.map((row) => ({
            collection: row.collection,
            recordId: row.record_id,
            version: Number(row.version),
            data: JSON.parse(row.data) as T,
            deletedAt: row.deleted_at,
            updatedAt: row.updated_at,
        }));
    }

    getPendingCount(): number {
        const row = this.db
            .prepare(`SELECT COUNT(*) AS cnt FROM outbox_operations WHERE status = 'pending'`)
            .get() as { cnt: number };
        return Number(row.cnt);
    }

    listConflicts(limit = 100): OperationEnvelope[] {
        const rows = this.db
            .prepare(
                `SELECT client_sequence, operation_id, project_id, device_id, collection, record_id,
                mutation_json, base_version, schema_version, created_at
         FROM outbox_operations
         WHERE status = 'conflict'
         ORDER BY client_sequence ASC
         LIMIT ?`,
            )
            .all(limit) as Array<{
                client_sequence: number;
                operation_id: string;
                project_id: string;
                device_id: string;
                collection: string;
                record_id: string;
                mutation_json: string;
                base_version: number;
                schema_version: number;
                created_at: string;
            }>;

        return rows.map((row) => ({
            operation_id: row.operation_id,
            project_id: row.project_id,
            device_id: row.device_id,
            client_sequence: Number(row.client_sequence),
            collection: row.collection,
            record_id: row.record_id,
            mutation: JSON.parse(row.mutation_json) as Mutation,
            base_version: Number(row.base_version),
            schema_version: Number(row.schema_version),
            created_at: row.created_at,
        }));
    }

    clearConflicts(): number {
        const res = this.db
            .prepare(`DELETE FROM outbox_operations WHERE status = 'conflict'`)
            .run();
        return Number(res.changes);
    }

    startAutoSync(options?: AutoSyncOptions): void {
        if (!this.autoSync) {
            this.autoSync = new WsAutoSyncController(
                this.serverUrl,
                this.token,
                () => this.sync(),
                options,
            );
        }
        this.autoSync.start();
    }

    stopAutoSync(): void {
        this.autoSync?.stop();
    }

    async sync(batchSize = 200): Promise<SyncReport> {
        const report: SyncReport = {
            pushedAccepted: 0,
            pushedAlreadyAccepted: 0,
            pushedConflicts: 0,
            pushedRejected: 0,
            pulledChanges: 0,
            outcomes: [],
        };

        // 1. Push pending outbox operations
        while (true) {
            const rawPending = this.listPendingOutbox(batchSize);
            if (rawPending.length === 0) break;

            // Quarantine any pre-existing invalid outbox entries locally so one bad op never
            // triggers a 422 that blocks all other valid records.
            const pending: OperationEnvelope[] = [];
            const invalidOutcomes: OperationOutcome[] = [];
            for (const op of rawPending) {
                if (
                    !isValidId(op.project_id) ||
                    !isValidId(op.device_id) ||
                    !isValidId(op.collection) ||
                    !isValidId(op.record_id)
                ) {
                    const rejected: OperationOutcome = {
                        status: "rejected",
                        operation_id: op.operation_id,
                        code: "VALIDATION_FAILED",
                        retryable: false,
                    };
                    invalidOutcomes.push(rejected);
                    report.outcomes.push(rejected);
                    report.pushedRejected += 1;
                } else {
                    pending.push(op);
                }
            }
            if (invalidOutcomes.length > 0) {
                this.recordPushOutcomes(invalidOutcomes);
            }
            if (pending.length === 0) continue;

            // Cap batch by UTF-8 byte size so large offline queues never hit the 2 MB HTTP limit.
            let batchBytes = 0;
            let batchCount = 0;
            for (const op of pending) {
                batchBytes += Buffer.byteLength(JSON.stringify(op)) + 1;
                if (batchCount > 0 && batchBytes > MAX_BATCH_BYTES) break;
                batchCount += 1;
            }
            pending.length = batchCount;

            const res = await fetch(`${this.serverUrl}/v1/sync/push`, {
                method: "POST",
                headers: {
                    "content-type": "application/json",
                    authorization: `Bearer ${this.token}`,
                },
                body: JSON.stringify({
                    protocol_version: PROTOCOL_VERSION,
                    operations: pending,
                }),
            });

            if (!res.ok) {
                const text = await res.text();
                throw new Error(`Push failed (${res.status}): ${text}`);
            }

            const pushResp = (await res.json()) as PushResponse;
            for (const outcome of pushResp.outcomes) {
                report.outcomes.push(outcome);
                if (outcome.status === "accepted") report.pushedAccepted += 1;
                else if (outcome.status === "already_accepted") report.pushedAlreadyAccepted += 1;
                else if (outcome.status === "conflict") report.pushedConflicts += 1;
                else if (outcome.status === "rejected") report.pushedRejected += 1;
            }

            this.recordPushOutcomes(pushResp.outcomes);
        }

        // 2. Pull server changes and advance cursor atomically
        while (true) {
            const cursor = this.getCursor();
            const params = new URLSearchParams({ limit: String(batchSize) });
            if (cursor) params.set("cursor", cursor);

            const res = await fetch(`${this.serverUrl}/v1/sync/pull?${params.toString()}`, {
                headers: { authorization: `Bearer ${this.token}` },
            });

            if (!res.ok) {
                const text = await res.text();
                throw new Error(`Pull failed (${res.status}): ${text}`);
            }

            const pullResp = (await res.json()) as PullResponse;
            report.pulledChanges += pullResp.changes.length;
            this.applyPullPage(pullResp.changes, pullResp.next_cursor);

            if (!pullResp.has_more) break;
        }

        return report;
    }

    close(): void {
        this.stopAutoSync();
        this.db.close();
    }

    private applyLocalWrite(collection: string, recordId: string, mutation: Mutation): string {
        assertValidId("collection", collection);
        assertValidId("recordId", recordId);
        validateMutationPayload(mutation);
        const now = new Date().toISOString();
        const operationId = generateUuidV7();

        this.db.exec("BEGIN IMMEDIATE");
        try {
            const existing = this.db
                .prepare(
                    `SELECT version, data, deleted_at FROM local_records
           WHERE collection = ? AND record_id = ?`,
                )
                .get(collection, recordId) as
                | { version: number; data: string; deleted_at: string | null }
                | undefined;

            let baseVersion = 0;

            if (mutation.type === "create") {
                if (existing && existing.deleted_at === null) {
                    throw new Error(`Record already exists: ${collection}/${recordId}`);
                }
                this.db
                    .prepare(
                        `INSERT OR REPLACE INTO local_records
             (collection, record_id, version, data, deleted_at, updated_at)
             VALUES (?, ?, 0, ?, NULL, ?)`,
                    )
                    .run(collection, recordId, JSON.stringify(mutation.data), now);
            } else if (mutation.type === "update") {
                if (!existing || existing.deleted_at !== null) {
                    throw new Error(`Record not found: ${collection}/${recordId}`);
                }
                baseVersion = Number(existing.version);
                const merged = { ...(JSON.parse(existing.data) as JsonObject), ...mutation.patch };
                this.db
                    .prepare(
                        `UPDATE local_records SET data = ?, updated_at = ?
             WHERE collection = ? AND record_id = ?`,
                    )
                    .run(JSON.stringify(merged), now, collection, recordId);
            } else {
                if (!existing || existing.deleted_at !== null) {
                    throw new Error(`Record not found: ${collection}/${recordId}`);
                }
                baseVersion = Number(existing.version);
                this.db
                    .prepare(
                        `UPDATE local_records SET deleted_at = ?, updated_at = ?
             WHERE collection = ? AND record_id = ?`,
                    )
                    .run(now, now, collection, recordId);
            }

            this.db
                .prepare(
                    `INSERT INTO outbox_operations
           (operation_id, project_id, device_id, collection, record_id, mutation_json, base_version, schema_version, status, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?)`,
                )
                .run(
                    operationId,
                    this.projectId,
                    this.deviceId,
                    collection,
                    recordId,
                    JSON.stringify(mutation),
                    baseVersion,
                    this.schemaVersion,
                    now,
                );

            this.db.exec("COMMIT");
            return operationId;
        } catch (err) {
            this.db.exec("ROLLBACK");
            throw err;
        }
    }

    private listPendingOutbox(limit: number): OperationEnvelope[] {
        const rows = this.db
            .prepare(
                `SELECT o.client_sequence, o.operation_id, o.project_id, o.device_id, o.collection, o.record_id,
                o.mutation_json, o.base_version, o.schema_version, o.created_at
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
         LIMIT ?`,
            )
            .all(limit) as Array<{
                client_sequence: number;
                operation_id: string;
                project_id: string;
                device_id: string;
                collection: string;
                record_id: string;
                mutation_json: string;
                base_version: number;
                schema_version: number;
                created_at: string;
            }>;

        return rows.map((row) => ({
            operation_id: row.operation_id,
            project_id: row.project_id,
            device_id: row.device_id,
            client_sequence: Number(row.client_sequence),
            collection: row.collection,
            record_id: row.record_id,
            mutation: JSON.parse(row.mutation_json) as Mutation,
            base_version: Number(row.base_version),
            schema_version: Number(row.schema_version),
            created_at: row.created_at,
        }));
    }

    private recordPushOutcomes(outcomes: OperationOutcome[]): void {
        this.db.exec("BEGIN IMMEDIATE");
        try {
            for (const outcome of outcomes) {
                if (outcome.status === "accepted" || outcome.status === "already_accepted") {
                    const target = this.db
                        .prepare(`SELECT collection, record_id FROM outbox_operations WHERE operation_id = ?`)
                        .get(outcome.operation_id) as { collection: string; record_id: string } | undefined;

                    this.db
                        .prepare(`UPDATE outbox_operations SET status = 'synced' WHERE operation_id = ?`)
                        .run(outcome.operation_id);

                    if (target) {
                        this.db
                            .prepare(
                                `UPDATE local_records SET version = MAX(version, ?)
                 WHERE collection = ? AND record_id = ?`,
                            )
                            .run(outcome.result_version, target.collection, target.record_id);

                        // Rebase next pending op for this record so sequential offline edits
                        // never self-conflict on a stale base_version.
                        this.db
                            .prepare(
                                `UPDATE outbox_operations
                 SET base_version = MAX(base_version, ?)
                 WHERE client_sequence = (
                     SELECT MIN(client_sequence)
                     FROM outbox_operations
                     WHERE status = 'pending'
                       AND collection = ?
                       AND record_id = ?
                 )`,
                            )
                            .run(outcome.result_version, target.collection, target.record_id);
                    }
                } else if (outcome.status === "conflict") {
                    const target = this.db
                        .prepare(`SELECT collection, record_id FROM outbox_operations WHERE operation_id = ?`)
                        .get(outcome.operation_id) as { collection: string; record_id: string } | undefined;

                    this.db
                        .prepare(`UPDATE outbox_operations SET status = 'conflict' WHERE operation_id = ?`)
                        .run(outcome.operation_id);

                    if (target) {
                        this.db
                            .prepare(
                                `UPDATE outbox_operations
                 SET status = 'conflict'
                 WHERE status = 'pending' AND collection = ? AND record_id = ?`,
                            )
                            .run(target.collection, target.record_id);

                        if (outcome.server_data !== undefined) {
                            const now = new Date().toISOString();
                            const deletedAt = outcome.server_deleted ? now : null;
                            this.db
                                .prepare(
                                    `INSERT INTO local_records (collection, record_id, version, data, deleted_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?)
                   ON CONFLICT(collection, record_id)
                   DO UPDATE SET version = excluded.version, data = excluded.data, deleted_at = excluded.deleted_at, updated_at = excluded.updated_at`,
                                )
                                .run(
                                    target.collection,
                                    target.record_id,
                                    outcome.current_version,
                                    JSON.stringify(outcome.server_data),
                                    deletedAt,
                                    now,
                                );
                        }
                    }
                } else {
                    this.db
                        .prepare(`UPDATE outbox_operations SET status = 'rejected' WHERE operation_id = ?`)
                        .run(outcome.operation_id);
                }
            }
            this.db.exec("COMMIT");
        } catch (err) {
            this.db.exec("ROLLBACK");
            throw err;
        }
    }

    private getCursor(): string | null {
        const row = this.db
            .prepare(`SELECT value FROM sync_state WHERE key = ?`)
            .get(LAST_CURSOR_KEY) as { value: string } | undefined;
        return row ? row.value : null;
    }

    private applyPullPage(changes: ChangeRecord[], nextCursor: string): void {
        const now = new Date().toISOString();
        this.db.exec("BEGIN IMMEDIATE");
        try {
            for (const change of changes) {
                const pendingRow = this.db
                    .prepare(
                        `SELECT COUNT(*) AS cnt FROM outbox_operations
             WHERE status = 'pending' AND collection = ? AND record_id = ?`,
                    )
                    .get(change.collection, change.record_id) as { cnt: number };
                if (Number(pendingRow.cnt) > 0) {
                    continue;
                }

                const isDeleted = change.payload._deleted === true;
                if (isDeleted) {
                    this.db
                        .prepare(
                            `INSERT INTO local_records (collection, record_id, version, data, deleted_at, updated_at)
               VALUES (?, ?, ?, '{}', ?, ?)
               ON CONFLICT(collection, record_id)
               DO UPDATE SET version = excluded.version, deleted_at = excluded.deleted_at, updated_at = excluded.updated_at`,
                        )
                        .run(change.collection, change.record_id, change.result_version, now, now);
                } else {
                    this.db
                        .prepare(
                            `INSERT INTO local_records (collection, record_id, version, data, deleted_at, updated_at)
               VALUES (?, ?, ?, ?, NULL, ?)
               ON CONFLICT(collection, record_id)
               DO UPDATE SET version = excluded.version, data = excluded.data, deleted_at = NULL, updated_at = excluded.updated_at`,
                        )
                        .run(
                            change.collection,
                            change.record_id,
                            change.result_version,
                            JSON.stringify(change.payload),
                            now,
                        );
                }
            }

            this.db
                .prepare(
                    `INSERT INTO sync_state (key, value, updated_at)
           VALUES (?, ?, ?)
           ON CONFLICT(key)
           DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at`,
                )
                .run(LAST_CURSOR_KEY, nextCursor, now);

            this.db.exec("COMMIT");
        } catch (err) {
            this.db.exec("ROLLBACK");
            throw err;
        }
    }
}