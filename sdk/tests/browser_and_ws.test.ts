import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
    AeonBrowserClient,
    buildWebSocketUrl,
    MemoryStorageAdapter,
} from "../src/browser.js";
import { AeonClient } from "../src/client.js";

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

test("AeonBrowserClient rebases sequential offline create -> update without self-conflict", async () => {
    const originalFetch = globalThis.fetch;
    const pushedBatches: Array<Array<{ operation_id: string; base_version: number }>> = [];
    let nextVersion = 0;

    globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/v1/sync/push")) {
            const body = JSON.parse(String(init?.body)) as {
                operations: Array<{ operation_id: string; base_version: number }>;
            };
            pushedBatches.push(body.operations);
            return new Response(
                JSON.stringify({
                    protocol_version: "0.1",
                    outcomes: body.operations.map((op) => {
                        assert.equal(op.base_version, nextVersion);
                        nextVersion += 1;
                        return {
                            status: "accepted",
                            operation_id: op.operation_id,
                            server_sequence: nextVersion,
                            result_version: nextVersion,
                        };
                    }),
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
        const report = await client.sync();

        assert.equal(report.pushedAccepted, 2);
        assert.equal(report.pushedConflicts, 0);
        assert.equal(report.pulledChanges, 1);
        assert.equal(await client.getPendingCount(), 0);
        assert.equal(pushedBatches.length, 2);
        assert.equal(pushedBatches[0][0].base_version, 0);
        assert.equal(pushedBatches[1][0].base_version, 1);

        const rec = await client.get<{ title: string; done: boolean }>("tasks", "t1");
        assert.equal(rec?.version, 2);
        assert.equal(rec?.data.done, true);

        const remoteRec = await client.get<{ title: string }>("tasks", "remote_1");
        assert.equal(remoteRec?.data.title, "From another device");

        await client.close();
    } finally {
        globalThis.fetch = originalFetch;
    }
});

test("AeonClient rebases sequential offline create -> update and protects pending writes from pull", async () => {
    const dir = mkdtempSync(join(tmpdir(), "aeon-seq-"));
    const originalFetch = globalThis.fetch;
    const pushedBatches: Array<Array<{ operation_id: string; base_version: number }>> = [];
    let serverVer = 0;

    try {
        const client = new AeonClient({
            dbPath: join(dir, "local.db"),
            serverUrl: "http://127.0.0.1:8080",
            projectId: "proj_seq_node",
            deviceId: "dev_node_1",
            token: "test_token",
        });

        globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
            const url = String(input);
            if (url.endsWith("/v1/sync/push")) {
                const body = JSON.parse(String(init?.body)) as {
                    operations: Array<{ operation_id: string; base_version: number }>;
                };
                pushedBatches.push(body.operations);
                return new Response(
                    JSON.stringify({
                        protocol_version: "0.1",
                        outcomes: body.operations.map((op) => {
                            assert.equal(op.base_version, serverVer);
                            serverVer += 1;
                            return {
                                status: "accepted",
                                operation_id: op.operation_id,
                                server_sequence: serverVer,
                                result_version: serverVer,
                            };
                        }),
                    }),
                    { status: 200, headers: { "content-type": "application/json" } },
                );
            }
            if (url.includes("/v1/sync/pull")) {
                // Simulate a local edit arriving mid-sync before pull applies
                client.update("inventory", "item_1", { quantity: 5 });
                return new Response(
                    JSON.stringify({
                        protocol_version: "0.1",
                        changes: [
                            {
                                change_id: "chg_2",
                                server_sequence: 2,
                                collection: "inventory",
                                record_id: "item_1",
                                result_version: 2,
                                payload: { name: "ThinkPad", quantity: 8 },
                            },
                        ],
                        next_cursor: "cursor_2",
                        has_more: false,
                    }),
                    { status: 200, headers: { "content-type": "application/json" } },
                );
            }
            return new Response("not found", { status: 404 });
        }) as typeof fetch;

        client.create("inventory", "item_1", { name: "ThinkPad", quantity: 10 });
        client.update("inventory", "item_1", { quantity: 8 });

        const report = await client.sync();
        assert.equal(report.pushedAccepted, 2);
        assert.equal(report.pushedConflicts, 0);
        assert.equal(pushedBatches.length, 2);
        assert.equal(pushedBatches[0][0].base_version, 0);
        assert.equal(pushedBatches[1][0].base_version, 1);

        // Local mid-sync edit (quantity: 5) must NOT have been overwritten back to 8 by pull!
        const rec = client.get<{ name: string; quantity: number }>("inventory", "item_1");
        assert.equal(rec?.data.quantity, 5);
        assert.equal(client.getPendingCount(), 1);
    } finally {
        globalThis.fetch = originalFetch;
        rmSync(dir, { recursive: true, force: true });
    }
});
