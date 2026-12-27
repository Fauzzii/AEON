export interface OverviewResponse {
    status: string;
    projects: number;
    devices: number;
    records: number;
    changes: number;
    processed_operations: number;
    open_conflicts: number;
}

export interface ProjectSummary {
    project_id: string;
    name: string;
    created_at: string;
    device_count: number;
    record_count: number;
}

export interface AdminChangeItem {
    server_sequence: number;
    project_id: string;
    operation_id: string;
    collection: string;
    record_id: string;
    result_version: number;
    payload: Record<string, unknown>;
    created_at: string;
}

export interface AdminConflictItem {
    conflict_id: number;
    project_id: string;
    device_id: string;
    operation_id: string;
    collection: string;
    record_id: string;
    base_version: number;
    server_version: number;
    client_mutation: Record<string, unknown>;
    server_data: Record<string, unknown>;
    status: "open" | "resolved" | string;
    resolution: string | null;
    created_at: string;
    resolved_at: string | null;
}

export type ConflictResolutionStrategy = "keep_server" | "force_client";

export interface ResolveConflictResponse {
    conflict_id: number;
    status: string;
    resolution: string;
    result_version: number | null;
    server_sequence: number | null;
}

export interface StudioSnapshot {
    ready: boolean;
    overview: OverviewResponse;
    projects: ProjectSummary[];
    changes: AdminChangeItem[];
    conflicts: AdminConflictItem[];
}

function buildAuthHeaders(adminToken: string): Record<string, string> {
    const headers: Record<string, string> = {};
    if (adminToken.trim()) {
        headers.authorization = `Bearer ${adminToken.trim()}`;
    }
    return headers;
}

export async function fetchStudioSnapshot(
    baseUrl: string,
    adminToken: string,
): Promise<StudioSnapshot> {
    const cleanUrl = baseUrl.replace(/\/+$/, "");
    const headers = buildAuthHeaders(adminToken);

    const [readyRes, overviewRes, projectsRes, changesRes, conflictsRes] = await Promise.all([
        fetch(`${cleanUrl}/ready`),
        fetch(`${cleanUrl}/v1/admin/overview`, { headers }),
        fetch(`${cleanUrl}/v1/admin/projects`, { headers }),
        fetch(`${cleanUrl}/v1/admin/changes?limit=50`, { headers }),
        fetch(`${cleanUrl}/v1/admin/conflicts?limit=50`, { headers }),
    ]);

    if (!overviewRes.ok) {
        throw new Error(`Overview request failed (${overviewRes.status})`);
    }
    if (!projectsRes.ok) {
        throw new Error(`Projects request failed (${projectsRes.status})`);
    }
    if (!changesRes.ok) {
        throw new Error(`Changes request failed (${changesRes.status})`);
    }
    if (!conflictsRes.ok) {
        throw new Error(`Conflicts request failed (${conflictsRes.status})`);
    }

    const [overview, projects, changes, conflicts] = (await Promise.all([
        overviewRes.json(),
        projectsRes.json(),
        changesRes.json(),
        conflictsRes.json(),
    ])) as [OverviewResponse, ProjectSummary[], AdminChangeItem[], AdminConflictItem[]];

    return {
        ready: readyRes.ok,
        overview,
        projects,
        changes,
        conflicts,
    };
}

export async function resolveConflict(
    baseUrl: string,
    adminToken: string,
    conflictId: number,
    strategy: ConflictResolutionStrategy,
): Promise<ResolveConflictResponse> {
    const cleanUrl = baseUrl.replace(/\/+$/, "");
    const headers: Record<string, string> = {
        ...buildAuthHeaders(adminToken),
        "content-type": "application/json",
    };

    const res = await fetch(`${cleanUrl}/v1/admin/conflicts/${conflictId}/resolve`, {
        method: "POST",
        headers,
        body: JSON.stringify({ strategy }),
    });

    if (!res.ok) {
        const text = await res.text().catch(() => "");
        throw new Error(`Resolve failed (${res.status}): ${text || res.statusText}`);
    }

    return (await res.json()) as ResolveConflictResponse;
}
