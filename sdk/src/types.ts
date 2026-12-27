export type JsonObject = Record<string, unknown>;

export type Mutation =
    | { type: "create"; data: JsonObject }
    | { type: "update"; patch: JsonObject }
    | { type: "delete" };

export interface OperationEnvelope {
    operation_id: string;
    project_id: string;
    device_id: string;
    client_sequence: number;
    collection: string;
    record_id: string;
    mutation: Mutation;
    base_version: number;
    schema_version: number;
    created_at: string;
}

export type OperationOutcome =
    | {
        status: "accepted";
        operation_id: string;
        server_sequence: number;
        result_version: number;
    }
    | {
        status: "already_accepted";
        operation_id: string;
        server_sequence: number;
        result_version: number;
    }
    | {
        status: "conflict";
        operation_id: string;
        code: string;
        current_version: number;
        server_data?: JsonObject;
        server_deleted?: boolean;
    }
    | {
        status: "rejected";
        operation_id: string;
        code: string;
        retryable: boolean;
    };

export interface PushResponse {
    protocol_version: string;
    outcomes: OperationOutcome[];
}

export interface ChangeRecord {
    change_id: string;
    server_sequence: number;
    collection: string;
    record_id: string;
    result_version: number;
    payload: JsonObject;
}

export interface PullResponse {
    protocol_version: string;
    changes: ChangeRecord[];
    next_cursor: string;
    has_more: boolean;
}

export interface LocalRecord<T = JsonObject> {
    collection: string;
    recordId: string;
    version: number;
    data: T;
    deletedAt: string | null;
    updatedAt: string;
}

export interface SyncReport {
    pushedAccepted: number;
    pushedAlreadyAccepted: number;
    pushedConflicts: number;
    pushedRejected: number;
    pulledChanges: number;
    outcomes: OperationOutcome[];
}

export interface AeonClientOptions {
    dbPath: string;
    serverUrl: string;
    projectId: string;
    deviceId: string;
    token: string;
    schemaVersion?: number;
}

export interface AutoSyncOptions {
    onSync?: (report: SyncReport) => void;
    onError?: (error: unknown) => void;
    reconnectBaseMs?: number;
    reconnectMaxMs?: number;
    syncOnConnect?: boolean;
}

export interface StoredOutboxEntry {
    clientSequence: number;
    operationId: string;
    projectId: string;
    deviceId: string;
    collection: string;
    recordId: string;
    mutation: Mutation;
    baseVersion: number;
    schemaVersion: number;
    status: "pending" | "acked" | "conflict" | "rejected";
    createdAt: string;
}

export interface AsyncStorageAdapter {
    getRecord<T = JsonObject>(collection: string, recordId: string): Promise<LocalRecord<T> | null>;
    listRecords<T = JsonObject>(collection: string): Promise<LocalRecord<T>[]>;
    applyLocalWrite(
        record: LocalRecord,
        outbox: Omit<StoredOutboxEntry, "clientSequence">,
    ): Promise<StoredOutboxEntry>;
    listPendingOutbox(limit: number): Promise<StoredOutboxEntry[]>;
    listOutboxByStatus(
        status: StoredOutboxEntry["status"],
        limit: number,
    ): Promise<StoredOutboxEntry[]>;
    clearOutboxByStatus(status: StoredOutboxEntry["status"]): Promise<number>;
    countPendingOutbox(): Promise<number>;
    markOutboxStatus(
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
    ): Promise<void>;
    getCursor(): Promise<string | null>;
    applyPullPage(changes: ChangeRecord[], nextCursor: string): Promise<void>;
    close(): Promise<void>;
}

export interface AeonBrowserClientOptions {
    dbName?: string;
    serverUrl: string;
    projectId: string;
    deviceId: string;
    token: string;
    schemaVersion?: number;
    storage?: AsyncStorageAdapter;
}