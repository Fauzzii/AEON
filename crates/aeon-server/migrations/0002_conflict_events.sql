CREATE TABLE IF NOT EXISTS conflict_events (
    conflict_id BIGSERIAL PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    device_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    collection TEXT NOT NULL,
    record_id TEXT NOT NULL,
    base_version BIGINT NOT NULL,
    server_version BIGINT NOT NULL,
    client_mutation JSONB NOT NULL,
    server_data JSONB NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    resolution TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    resolved_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_conflict_events_status_created
    ON conflict_events (status, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_conflict_events_project_created
    ON conflict_events (project_id, created_at DESC);
