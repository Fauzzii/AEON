export interface OverviewResponse {
    status: string;
    projects: number;
    devices: number;
    records: number;
    changes: number;
    processed_operations: number;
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

export interface StudioSnapshot {
    ready: boolean;
    overview: OverviewResponse;
    projects: ProjectSummary[];
    changes: AdminChangeItem[];
}

export async function fetchStudioSnapshot(
    baseUrl: string,
    adminToken: string,
): Promise<StudioSnapshot> {
    const cleanUrl = baseUrl.replace(/\/+$/, "");
    const headers: Record<string, string> = {};
    if (adminToken.trim()) {
        headers.authorization = `Bearer ${adminToken.trim()}`;
    }

    const [readyRes, overviewRes, projectsRes, changesRes] = await Promise.all([
        fetch(`${cleanUrl}/ready`),
        fetch(`${cleanUrl}/v1/admin/overview`, { headers }),
        fetch(`${cleanUrl}/v1/admin/projects`, { headers }),
        fetch(`${cleanUrl}/v1/admin/changes?limit=50`, { headers }),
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

    const [overview, projects, changes] = (await Promise.all([
        overviewRes.json(),
        projectsRes.json(),
        changesRes.json(),
    ])) as [OverviewResponse, ProjectSummary[], AdminChangeItem[]];

    return {
        ready: readyRes.ok,
        overview,
        projects,
        changes,
    };
}