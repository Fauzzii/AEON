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

export interface MnemosyneClientOptions {
    dbPath: string;
    serverUrl: string;
    projectId: string;
    deviceId: string;
    token: string;
    schemaVersion?: number;
}