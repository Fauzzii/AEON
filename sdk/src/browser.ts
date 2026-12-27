import { WsAutoSyncController } from "./realtime.js";
import type {
    AeonBrowserClientOptions,
    AsyncStorageAdapter,
    AutoSyncOptions,
    ChangeRecord,
    JsonObject,
    LocalRecord,
    Mutation,
    OperationEnvelope,
    PullResponse,
    PushResponse,
    StoredOutboxEntry,
    SyncReport,
} from "./types.js";

const PROTOCOL_VERSION = "0.1";
const CURSOR_KEY = "last_cursor";
const MAX_IDENTIFIER_LEN = 256;
const MAX_BATCH_BYTES = 1_500_000;
const utf8Encoder = new TextEncoder();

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
    if (utf8Encoder.encode(serialized).length > MAX_BATCH_BYTES) {
        throw new Error(`Mutation payload exceeds ${MAX_BATCH_BYTES} byte limit`);
    }
}

function generateUuidV7(): string {
    const bytes = new Uint8Array(16);
    globalThis.crypto.getRandomValues(bytes);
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

function recordKey(collection: string, recordId: string): string {
    return `${collection}\u0000${recordId}`;
}

export class MemoryStorageAdapter implements AsyncStorageAdapter {
    private readonly records = new Map<string, LocalRecord>();
    private readonly outbox: StoredOutboxEntry[] = [];
    private nextSeq = 1;
    private cursor: string | null = null;

    async getRecord<T = JsonObject>(
        collection: string,
        recordId: string,
    ): Promise<LocalRecord<T> | null> {
        const rec = this.records.get(recordKey(collection, recordId));
        return rec ? ({ ...rec, data: structuredClone(rec.data) } as LocalRecord<T>) : null;
    }

    async listRecords<T = JsonObject>(collection: string): Promise<LocalRecord<T>[]> {
        const out: LocalRecord<T>[] = [];
        for (const rec of this.records.values()) {
            if (rec.collection === collection && rec.deletedAt === null) {
                out.push({ ...rec, data: structuredClone(rec.data) } as LocalRecord<T>);
            }
        }
        return out.sort((a, b) => a.recordId.localeCompare(b.recordId));
    }

    async applyLocalWrite(
        record: LocalRecord,
        outbox: Omit<StoredOutboxEntry, "clientSequence">,
    ): Promise<StoredOutboxEntry> {
        this.records.set(recordKey(record.collection, record.recordId), {
            ...record,
            data: structuredClone(record.data),
        });
        const entry: StoredOutboxEntry = {
            ...outbox,
            clientSequence: this.nextSeq++,
        };
        this.outbox.push(entry);
        return entry;
    }

    async listPendingOutbox(limit: number): Promise<StoredOutboxEntry[]> {
        const seen = new Set<string>();
        const eligible: StoredOutboxEntry[] = [];
        for (const o of this.outbox) {
            if (o.status !== "pending") continue;
            const key = recordKey(o.collection, o.recordId);
            if (seen.has(key)) continue;
            seen.add(key);
            eligible.push({ ...o });
            if (eligible.length >= limit) break;
        }
        return eligible;
    }

    async countPendingOutbox(): Promise<number> {
        return this.outbox.filter((o) => o.status === "pending").length;
    }

    async listOutboxByStatus(
        status: StoredOutboxEntry["status"],
        limit: number,
    ): Promise<StoredOutboxEntry[]> {
        return this.outbox
            .filter((o) => o.status === status)
            .slice(0, limit)
            .map((o) => ({ ...o, mutation: structuredClone(o.mutation) }));
    }

    async clearOutboxByStatus(status: StoredOutboxEntry["status"]): Promise<number> {
        let removed = 0;
        for (let i = this.outbox.length - 1; i >= 0; i--) {
            if (this.outbox[i].status === status) {
                this.outbox.splice(i, 1);
                removed += 1;
            }
        }
        return removed;
    }

    async markOutboxStatus(
        operationId: string,
        status: StoredOutboxEntry["status"],
        acceptedVersion?: { collection: string; recordId: string; version: number },
        conflictState?: {
            collection: string;
            recordId: string;
            currentVersion: number;
            serverData?: JsonObject;
            serverDeleted?: boolean;
        },
    ): Promise<void> {
        const entry = this.outbox.find((o) => o.operationId === operationId);
        if (entry) entry.status = status;
        if (acceptedVersion) {
            const key = recordKey(acceptedVersion.collection, acceptedVersion.recordId);
            const rec = this.records.get(key);
            if (rec) rec.version = Math.max(rec.version, acceptedVersion.version);
            const nextPending = this.outbox.find(
                (o) =>
                    o.status === "pending" &&
                    o.collection === acceptedVersion.collection &&
                    o.recordId === acceptedVersion.recordId,
            );
            if (nextPending) {
                nextPending.baseVersion = acceptedVersion.version;
            }
        }
        if (conflictState) {
            for (const o of this.outbox) {
                if (
                    o.status === "pending" &&
                    o.collection === conflictState.collection &&
                    o.recordId === conflictState.recordId
                ) {
                    o.status = "conflict";
                }
            }
            if (conflictState.serverData !== undefined) {
                const now = new Date().toISOString();
                this.records.set(recordKey(conflictState.collection, conflictState.recordId), {
                    collection: conflictState.collection,
                    recordId: conflictState.recordId,
                    version: conflictState.currentVersion,
                    data: structuredClone(conflictState.serverData),
                    deletedAt: conflictState.serverDeleted ? now : null,
                    updatedAt: now,
                });
            }
        }
    }

    async getCursor(): Promise<string | null> {
        return this.cursor;
    }

    async applyPullPage(changes: ChangeRecord[], nextCursor: string): Promise<void> {
        const now = new Date().toISOString();
        const pendingKeys = new Set(
            this.outbox
                .filter((o) => o.status === "pending")
                .map((o) => recordKey(o.collection, o.recordId)),
        );
        for (const change of changes) {
            const key = recordKey(change.collection, change.record_id);
            if (pendingKeys.has(key)) continue;
            const isDeleted = change.payload._deleted === true;
            this.records.set(key, {
                collection: change.collection,
                recordId: change.record_id,
                version: change.result_version,
                data: isDeleted ? {} : structuredClone(change.payload),
                deletedAt: isDeleted ? now : null,
                updatedAt: now,
            });
        }
        this.cursor = nextCursor;
    }

    async close(): Promise<void> {}
}

export class IndexedDbStorageAdapter implements AsyncStorageAdapter {
    private dbPromise: Promise<IDBDatabase> | null = null;

    constructor(private readonly dbName: string) {}

    private openDb(): Promise<IDBDatabase> {
        if (this.dbPromise) return this.dbPromise;
        this.dbPromise = new Promise((resolve, reject) => {
            const req = globalThis.indexedDB.open(this.dbName, 1);
            req.onupgradeneeded = () => {
                const db = req.result;
                if (!db.objectStoreNames.contains("local_records")) {
                    db.createObjectStore("local_records", { keyPath: ["collection", "recordId"] });
                }
                if (!db.objectStoreNames.contains("outbox_operations")) {
                    const store = db.createObjectStore("outbox_operations", {
                        keyPath: "clientSequence",
                        autoIncrement: true,
                    });
                    store.createIndex("by_operation_id", "operationId", { unique: true });
                }
                if (!db.objectStoreNames.contains("sync_state")) {
                    db.createObjectStore("sync_state", { keyPath: "key" });
                }
            };
            req.onsuccess = () => resolve(req.result);
            req.onerror = () => reject(req.error);
        });
        return this.dbPromise;
    }

    async getRecord<T = JsonObject>(
        collection: string,
        recordId: string,
    ): Promise<LocalRecord<T> | null> {
        const db = await this.openDb();
        return new Promise((resolve, reject) => {
            const tx = db.transaction("local_records", "readonly");
            const req = tx.objectStore("local_records").get([collection, recordId]);
            req.onsuccess = () => resolve((req.result as LocalRecord<T> | undefined) ?? null);
            req.onerror = () => reject(req.error);
        });
    }

    async listRecords<T = JsonObject>(collection: string): Promise<LocalRecord<T>[]> {
        const db = await this.openDb();
        return new Promise((resolve, reject) => {
            const tx = db.transaction("local_records", "readonly");
            const req = tx.objectStore("local_records").getAll();
            req.onsuccess = () => {
                const all = (req.result as LocalRecord<T>[]) ?? [];
                resolve(
                    all
                        .filter((r) => r.collection === collection && r.deletedAt === null)
                        .sort((a, b) => a.recordId.localeCompare(b.recordId)),
                );
            };
            req.onerror = () => reject(req.error);
        });
    }

    async applyLocalWrite(
        record: LocalRecord,
        outbox: Omit<StoredOutboxEntry, "clientSequence">,
    ): Promise<StoredOutboxEntry> {
        const db = await this.openDb();
        return new Promise((resolve, reject) => {
            const tx = db.transaction(["local_records", "outbox_operations"], "readwrite");
            tx.objectStore("local_records").put(record);
            const addReq = tx.objectStore("outbox_operations").add(outbox);
            let seq = 0;
            addReq.onsuccess = () => {
                seq = Number(addReq.result);
            };
            tx.oncomplete = () => resolve({ ...outbox, clientSequence: seq });
            tx.onerror = () => reject(tx.error);
        });
    }

    async listPendingOutbox(limit: number): Promise<StoredOutboxEntry[]> {
        const db = await this.openDb();
        return new Promise((resolve, reject) => {
            const tx = db.transaction("outbox_operations", "readonly");
            const req = tx.objectStore("outbox_operations").getAll();
            req.onsuccess = () => {
                const all = ((req.result as StoredOutboxEntry[]) ?? []).sort(
                    (a, b) => a.clientSequence - b.clientSequence,
                );
                const seen = new Set<string>();
                const eligible: StoredOutboxEntry[] = [];
                for (const o of all) {
                    if (o.status !== "pending") continue;
                    const key = recordKey(o.collection, o.recordId);
                    if (seen.has(key)) continue;
                    seen.add(key);
                    eligible.push(o);
                    if (eligible.length >= limit) break;
                }
                resolve(eligible);
            };
            req.onerror = () => reject(req.error);
        });
    }

    async countPendingOutbox(): Promise<number> {
        const db = await this.openDb();
        return new Promise((resolve, reject) => {
            const tx = db.transaction("outbox_operations", "readonly");
            const req = tx.objectStore("outbox_operations").getAll();
            req.onsuccess = () => {
                const all = (req.result as StoredOutboxEntry[]) ?? [];
                resolve(all.filter((o) => o.status === "pending").length);
            };
            req.onerror = () => reject(req.error);
        });
    }

    async listOutboxByStatus(
        status: StoredOutboxEntry["status"],
        limit: number,
    ): Promise<StoredOutboxEntry[]> {
        const db = await this.openDb();
        return new Promise((resolve, reject) => {
            const tx = db.transaction("outbox_operations", "readonly");
            const req = tx.objectStore("outbox_operations").getAll();
            req.onsuccess = () => {
                const all = ((req.result as StoredOutboxEntry[]) ?? []).sort(
                    (a, b) => a.clientSequence - b.clientSequence,
                );
                resolve(all.filter((o) => o.status === status).slice(0, limit));
            };
            req.onerror = () => reject(req.error);
        });
    }

    async clearOutboxByStatus(status: StoredOutboxEntry["status"]): Promise<number> {
        const db = await this.openDb();
        return new Promise((resolve, reject) => {
            const tx = db.transaction("outbox_operations", "readwrite");
            const store = tx.objectStore("outbox_operations");
            const req = store.getAll();
            let removed = 0;
            req.onsuccess = () => {
                const all = (req.result as StoredOutboxEntry[]) ?? [];
                for (const entry of all) {
                    if (entry.status === status) {
                        store.delete(entry.clientSequence);
                        removed += 1;
                    }
                }
            };
            tx.oncomplete = () => resolve(removed);
            tx.onerror = () => reject(tx.error);
        });
    }

    async markOutboxStatus(
        operationId: string,
        status: StoredOutboxEntry["status"],
        acceptedVersion?: { collection: string; recordId: string; version: number },
        conflictState?: {
            collection: string;
            recordId: string;
            currentVersion: number;
            serverData?: JsonObject;
            serverDeleted?: boolean;
        },
    ): Promise<void> {
        const db = await this.openDb();
        return new Promise((resolve, reject) => {
            const needsRecords = Boolean(acceptedVersion || conflictState?.serverData !== undefined);
            const stores = needsRecords
                ? ["outbox_operations", "local_records"]
                : ["outbox_operations"];
            const tx = db.transaction(stores, "readwrite");
            const outboxStore = tx.objectStore("outbox_operations");
            const allReq = outboxStore.getAll();
            allReq.onsuccess = () => {
                const all = ((allReq.result as StoredOutboxEntry[]) ?? []).sort(
                    (a, b) => a.clientSequence - b.clientSequence,
                );
                const target = all.find((o) => o.operationId === operationId);
                if (target) {
                    target.status = status;
                    outboxStore.put(target);
                }
                if (acceptedVersion) {
                    const nextPending = all.find(
                        (o) =>
                            o.operationId !== operationId &&
                            o.status === "pending" &&
                            o.collection === acceptedVersion.collection &&
                            o.recordId === acceptedVersion.recordId,
                    );
                    if (nextPending) {
                        nextPending.baseVersion = acceptedVersion.version;
                        outboxStore.put(nextPending);
                    }
                }
                if (conflictState) {
                    for (const o of all) {
                        if (
                            o.operationId !== operationId &&
                            o.status === "pending" &&
                            o.collection === conflictState.collection &&
                            o.recordId === conflictState.recordId
                        ) {
                            o.status = "conflict";
                            outboxStore.put(o);
                        }
                    }
                }
            };
            if (acceptedVersion) {
                const recStore = tx.objectStore("local_records");
                const recReq = recStore.get([acceptedVersion.collection, acceptedVersion.recordId]);
                recReq.onsuccess = () => {
                    const rec = recReq.result as LocalRecord | undefined;
                    if (rec) {
                        rec.version = Math.max(rec.version, acceptedVersion.version);
                        recStore.put(rec);
                    }
                };
            }
            if (conflictState?.serverData !== undefined) {
                const now = new Date().toISOString();
                tx.objectStore("local_records").put({
                    collection: conflictState.collection,
                    recordId: conflictState.recordId,
                    version: conflictState.currentVersion,
                    data: conflictState.serverData,
                    deletedAt: conflictState.serverDeleted ? now : null,
                    updatedAt: now,
                } satisfies LocalRecord);
            }
            tx.oncomplete = () => resolve();
            tx.onerror = () => reject(tx.error);
        });
    }

    async getCursor(): Promise<string | null> {
        const db = await this.openDb();
        return new Promise((resolve, reject) => {
            const tx = db.transaction("sync_state", "readonly");
            const req = tx.objectStore("sync_state").get(CURSOR_KEY);
            req.onsuccess = () => {
                const row = req.result as { key: string; value: string } | undefined;
                resolve(row ? row.value : null);
            };
            req.onerror = () => reject(req.error);
        });
    }

    async applyPullPage(changes: ChangeRecord[], nextCursor: string): Promise<void> {
        const db = await this.openDb();
        const now = new Date().toISOString();
        return new Promise((resolve, reject) => {
            const tx = db.transaction(
                ["local_records", "outbox_operations", "sync_state"],
                "readwrite",
            );
            const recStore = tx.objectStore("local_records");
            const outboxReq = tx.objectStore("outbox_operations").getAll();
            outboxReq.onsuccess = () => {
                const allOutbox = (outboxReq.result as StoredOutboxEntry[]) ?? [];
                const pendingKeys = new Set(
                    allOutbox
                        .filter((o) => o.status === "pending")
                        .map((o) => recordKey(o.collection, o.recordId)),
                );
                for (const change of changes) {
                    if (pendingKeys.has(recordKey(change.collection, change.record_id))) {
                        continue;
                    }
                    const isDeleted = change.payload._deleted === true;
                    recStore.put({
                        collection: change.collection,
                        recordId: change.record_id,
                        version: change.result_version,
                        data: isDeleted ? {} : change.payload,
                        deletedAt: isDeleted ? now : null,
                        updatedAt: now,
                    } satisfies LocalRecord);
                }
                tx.objectStore("sync_state").put({
                    key: CURSOR_KEY,
                    value: nextCursor,
                    updatedAt: now,
                });
            };
            tx.oncomplete = () => resolve();
            tx.onerror = () => reject(tx.error);
        });
    }

    async close(): Promise<void> {
        if (!this.dbPromise) return;
        const db = await this.dbPromise;
        db.close();
        this.dbPromise = null;
    }
}

export class AeonBrowserClient {
    private readonly storage: AsyncStorageAdapter;
    private readonly serverUrl: string;
    private readonly projectId: string;
    private readonly deviceId: string;
    private readonly token: string;
    private readonly schemaVersion: number;
    private autoSync: WsAutoSyncController | null = null;
    private writeQueue: Promise<unknown> = Promise.resolve();

    constructor(options: AeonBrowserClientOptions) {
        assertValidId("projectId", options.projectId);
        assertValidId("deviceId", options.deviceId);
        this.serverUrl = options.serverUrl.replace(/\/+$/, "");
        this.projectId = options.projectId;
        this.deviceId = options.deviceId;
        this.token = options.token;
        this.schemaVersion = options.schemaVersion ?? 1;
        this.storage =
            options.storage ??
            new IndexedDbStorageAdapter(options.dbName ?? `aeon_${options.projectId}`);
    }

    async create(collection: string, recordId: string, data: JsonObject): Promise<string> {
        return this.applyLocalWrite(collection, recordId, { type: "create", data });
    }

    async update(collection: string, recordId: string, patch: JsonObject): Promise<string> {
        return this.applyLocalWrite(collection, recordId, { type: "update", patch });
    }

    async delete(collection: string, recordId: string): Promise<string> {
        return this.applyLocalWrite(collection, recordId, { type: "delete" });
    }

    async get<T = JsonObject>(collection: string, recordId: string): Promise<LocalRecord<T> | null> {
        return this.storage.getRecord<T>(collection, recordId);
    }

    async list<T = JsonObject>(collection: string): Promise<LocalRecord<T>[]> {
        return this.storage.listRecords<T>(collection);
    }

    async getPendingCount(): Promise<number> {
        return this.storage.countPendingOutbox();
    }

    async listConflicts(limit = 100): Promise<StoredOutboxEntry[]> {
        return this.storage.listOutboxByStatus("conflict", limit);
    }

    async clearConflicts(): Promise<number> {
        return this.storage.clearOutboxByStatus("conflict");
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

    async close(): Promise<void> {
        this.stopAutoSync();
        await this.storage.close();
    }

    private enqueueStorage<T>(fn: () => Promise<T>): Promise<T> {
        const run = this.writeQueue.then(fn);
        this.writeQueue = run.catch(() => undefined);
        return run;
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

        while (true) {
            const rawPending = await this.enqueueStorage(() =>
                this.storage.listPendingOutbox(batchSize),
            );
            if (rawPending.length === 0) break;

            const pending: StoredOutboxEntry[] = [];
            for (const op of rawPending) {
                if (
                    !isValidId(op.projectId) ||
                    !isValidId(op.deviceId) ||
                    !isValidId(op.collection) ||
                    !isValidId(op.recordId)
                ) {
                    const rejected = {
                        status: "rejected" as const,
                        operation_id: op.operationId,
                        code: "VALIDATION_FAILED",
                        retryable: false,
                    };
                    report.outcomes.push(rejected);
                    report.pushedRejected += 1;
                    await this.enqueueStorage(() =>
                        this.storage.markOutboxStatus(op.operationId, "rejected"),
                    );
                } else {
                    pending.push(op);
                }
            }
            if (pending.length === 0) continue;

            const allEnvelopes: OperationEnvelope[] = pending.map((p) => ({
                operation_id: p.operationId,
                project_id: p.projectId,
                device_id: p.deviceId,
                client_sequence: p.clientSequence,
                collection: p.collection,
                record_id: p.recordId,
                mutation: p.mutation,
                base_version: p.baseVersion,
                schema_version: p.schemaVersion,
                created_at: p.createdAt,
            }));

            let batchBytes = 0;
            let batchCount = 0;
            for (const env of allEnvelopes) {
                batchBytes += utf8Encoder.encode(JSON.stringify(env)).length + 1;
                if (batchCount > 0 && batchBytes > MAX_BATCH_BYTES) break;
                batchCount += 1;
            }
            const envelopes = allEnvelopes.slice(0, batchCount);

            const res = await fetch(`${this.serverUrl}/v1/sync/push`, {
                method: "POST",
                headers: {
                    "content-type": "application/json",
                    authorization: `Bearer ${this.token}`,
                },
                body: JSON.stringify({
                    protocol_version: PROTOCOL_VERSION,
                    operations: envelopes,
                }),
            });

            if (!res.ok) {
                throw new Error(`Push failed (${res.status}): ${await res.text()}`);
            }

            const pushRes = (await res.json()) as PushResponse;
            const byOpId = new Map(pending.map((p) => [p.operationId, p]));

            await this.enqueueStorage(async () => {
                for (const outcome of pushRes.outcomes) {
                    report.outcomes.push(outcome);
                    const entry = byOpId.get(outcome.operation_id);
                    if (outcome.status === "accepted") {
                        report.pushedAccepted += 1;
                        await this.storage.markOutboxStatus(
                            outcome.operation_id,
                            "acked",
                            entry
                                ? {
                                      collection: entry.collection,
                                      recordId: entry.recordId,
                                      version: outcome.result_version,
                                  }
                                : undefined,
                        );
                    } else if (outcome.status === "already_accepted") {
                        report.pushedAlreadyAccepted += 1;
                        await this.storage.markOutboxStatus(
                            outcome.operation_id,
                            "acked",
                            entry
                                ? {
                                      collection: entry.collection,
                                      recordId: entry.recordId,
                                      version: outcome.result_version,
                                  }
                                : undefined,
                        );
                    } else if (outcome.status === "conflict") {
                        report.pushedConflicts += 1;
                        await this.storage.markOutboxStatus(
                            outcome.operation_id,
                            "conflict",
                            undefined,
                            entry
                                ? {
                                      collection: entry.collection,
                                      recordId: entry.recordId,
                                      currentVersion: outcome.current_version,
                                      serverData: outcome.server_data,
                                      serverDeleted: outcome.server_deleted,
                                  }
                                : undefined,
                        );
                    } else {
                        report.pushedRejected += 1;
                        await this.storage.markOutboxStatus(outcome.operation_id, "rejected");
                    }
                }
            });
        }

        while (true) {
            const cursor = await this.storage.getCursor();
            const params = new URLSearchParams({ limit: String(batchSize) });
            if (cursor) params.set("cursor", cursor);

            const res = await fetch(`${this.serverUrl}/v1/sync/pull?${params.toString()}`, {
                headers: {
                    authorization: `Bearer ${this.token}`,
                },
            });

            if (!res.ok) {
                throw new Error(`Pull failed (${res.status}): ${await res.text()}`);
            }

            const pullRes = (await res.json()) as PullResponse;
            await this.enqueueStorage(() =>
                this.storage.applyPullPage(pullRes.changes, pullRes.next_cursor),
            );
            report.pulledChanges += pullRes.changes.length;

            if (!pullRes.has_more) break;
        }

        return report;
    }

    private applyLocalWrite(
        collection: string,
        recordId: string,
        mutation: Mutation,
    ): Promise<string> {
        return this.enqueueStorage(() =>
            this.applyLocalWriteUnsafe(collection, recordId, mutation),
        );
    }

    private async applyLocalWriteUnsafe(
        collection: string,
        recordId: string,
        mutation: Mutation,
    ): Promise<string> {
        assertValidId("collection", collection);
        assertValidId("recordId", recordId);
        validateMutationPayload(mutation);
        const now = new Date().toISOString();
        const existing = await this.storage.getRecord(collection, recordId);
        const baseVersion = existing?.version ?? 0;

        let nextRecord: LocalRecord;
        if (mutation.type === "create") {
            if (existing && existing.deletedAt === null) {
                throw new Error(`Record already exists: ${collection}/${recordId}`);
            }
            nextRecord = {
                collection,
                recordId,
                version: existing?.deletedAt ? existing.version : 0,
                data: mutation.data,
                deletedAt: null,
                updatedAt: now,
            };
        } else if (mutation.type === "update") {
            if (!existing || existing.deletedAt !== null) {
                throw new Error(`Cannot update missing or deleted record ${collection}/${recordId}`);
            }
            nextRecord = {
                ...existing,
                data: { ...existing.data, ...mutation.patch },
                updatedAt: now,
            };
        } else {
            if (!existing) {
                throw new Error(`Cannot delete missing record ${collection}/${recordId}`);
            }
            nextRecord = {
                ...existing,
                deletedAt: now,
                updatedAt: now,
            };
        }

        const operationId = generateUuidV7();
        await this.storage.applyLocalWrite(nextRecord, {
            operationId,
            projectId: this.projectId,
            deviceId: this.deviceId,
            collection,
            recordId,
            mutation,
            baseVersion,
            schemaVersion: this.schemaVersion,
            status: "pending",
            createdAt: now,
        });

        return operationId;
    }
}

export { buildWebSocketUrl, WsAutoSyncController } from "./realtime.js";
export type {
    AeonBrowserClientOptions,
    AsyncStorageAdapter,
    AutoSyncOptions,
    ChangeRecord,
    JsonObject,
    LocalRecord,
    Mutation,
    OperationEnvelope,
    OperationOutcome,
    PullResponse,
    PushResponse,
    StoredOutboxEntry,
    SyncReport,
} from "./types.js";
