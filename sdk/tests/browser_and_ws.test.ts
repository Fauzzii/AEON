import assert from "node:assert/strict";
import test from "node:test";
import {
    AeonBrowserClient,
    buildWebSocketUrl,
    MemoryStorageAdapter,
} from "../src/browser.js";

test("buildWebSocketUrl converts http/https and encodes token", () => {
    assert.equal(
        buildWebSocketUrl("http://127.0.0.1:8080/", "tok 123"),
        "ws://127.0.0.1:8080/v1/sync/ws?token=tok%20123",
    );
    assert.equal(
        buildWebSocketUrl("https://sync.example.com", "aeon_abc"),
        "wss://sync.example.com/v1/sync/ws?token=aeon_abc",
    );
});

test("AeonBrowserClient supports offline writes, sync push/pull, and cursor persistence", async () => {
    const originalFetch = globalThis.fetch;
    const pushedBatches: unknown[] = [];

    globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/v1/sync/push")) {
            const body = JSON.parse(String(init?.body)) as {
                operations: Array<{ operation_id: string }>;
            };
            pushedBatches.push(body);
            return new Response(
                JSON.stringify({
                    protocol_version: "0.1",
                    outcomes: body.operations.map((op, i) => ({
                        status: "accepted",
                        operation_id: op.operation_id,
                        server_sequence: i + 1,
                        result_version: i + 1,
                    })),
                }),
                { status: 200, headers: { "content-type": "application/json" } },
            );
        }

        if (url.includes("/v1/sync/pull")) {
            return new Response(
                JSON.stringify({
                    protocol_version: "0.1",
                    changes: [
                        {
                            change_id: "chg_remote_1",
                            server_sequence: 10,
                            collection: "tasks",
                            record_id: "remote_1",
                            result_version: 1,
                            payload: { title: "From another device", done: false },
                        },
                    ],
                    next_cursor: "cursor_10",
                    has_more: false,
                }),
                { status: 200, headers: { "content-type": "application/json" } },
            );
        }

        return new Response("not found", { status: 404 });
    }) as typeof fetch;

    try {
        const client = new AeonBrowserClient({
            serverUrl: "http://127.0.0.1:8080",
            projectId: "proj_browser_test",
            deviceId: "browser_tab_1",
            token: "test_token",
            storage: new MemoryStorageAdapter(),
        });

        await client.create("tasks", "t1", { title: "Offline task", done: false });
        await client.update("tasks", "t1", { done: true });

        assert.equal(await client.getPendingCount(), 2);
        const localBeforeSync = await client.get<{ title: string; done: boolean }>("tasks", "t1");
        assert.equal(localBeforeSync?.data.done, true);

        const report = await client.sync();
        assert.equal(report.pushedAccepted, 2);
        assert.equal(report.pulledChanges, 1);
        assert.equal(await client.getPendingCount(), 0);
        assert.equal(pushedBatches.length, 1);

        const remoteRec = await client.get<{ title: string }>("tasks", "remote_1");
        assert.equal(remoteRec?.data.title, "From another device");
        assert.equal((await client.list("tasks")).length, 2);

        await client.close();
    } finally {
        globalThis.fetch = originalFetch;
    }
});
