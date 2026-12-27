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

test("Node and Browser SDKs recover cleanly and allow new edits after a conflict", async () => {
    const dir = mkdtempSync(join(tmpdir(), "aeon-post-conflict-"));
    const originalFetch = globalThis.fetch;
    let pushCall = 0;

    globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/v1/sync/push")) {
            pushCall += 1;
            const body = JSON.parse(String(init?.body)) as {
                operations: Array<{ operation_id: string; base_version: number }>;
            };
            if (pushCall % 2 === 1) {
                // First push conflicts and returns authoritative server state (v5, quantity: 100)
                return new Response(
                    JSON.stringify({
                        protocol_version: "0.1",
                        outcomes: [
                            {
                                status: "conflict",
                                operation_id: body.operations[0].operation_id,
                                code: "STALE_BASE_VERSION",
                                current_version: 5,
                                server_data: { name: "Coffee", quantity: 100 },
                                server_deleted: false,
                            },
                        ],
                    }),
                    { status: 200, headers: { "content-type": "application/json" } },
                );
            }
            // Second push (after conflict) must carry base_version = 5 and succeed as v6
            assert.equal(body.operations[0].base_version, 5);
            return new Response(
                JSON.stringify({
                    protocol_version: "0.1",
                    outcomes: [
                        {
                            status: "accepted",
                            operation_id: body.operations[0].operation_id,
                            server_sequence: 6,
                            result_version: 6,
                        },
                    ],
                }),
                { status: 200, headers: { "content-type": "application/json" } },
            );
        }
        if (url.includes("/v1/sync/pull")) {
            return new Response(
                JSON.stringify({
                    protocol_version: "0.1",
                    changes: [],
                    next_cursor: "cursor_empty",
                    has_more: false,
                }),
                { status: 200, headers: { "content-type": "application/json" } },
            );
        }
        return new Response("not found", { status: 404 });
    }) as typeof fetch;

    try {
        // 1. Node AeonClient
        const nodeClient = new AeonClient({
            dbPath: join(dir, "node.db"),
            serverUrl: "http://127.0.0.1:8080",
            projectId: "proj_conflict_recovery",
            deviceId: "dev_node",
            token: "tok",
        });
        nodeClient.create("items", "coffee", { name: "Coffee", quantity: 5 });
        const r1 = await nodeClient.sync();
        assert.equal(r1.pushedConflicts, 1);
        assert.equal(nodeClient.getPendingCount(), 0);
        assert.equal(nodeClient.listConflicts().length, 1);
        assert.equal(nodeClient.clearConflicts(), 1);
        assert.equal(nodeClient.listConflicts().length, 0);
        assert.equal(nodeClient.get<{ quantity: number }>("items", "coffee")?.data.quantity, 100);
        assert.equal(nodeClient.get("items", "coffee")?.version, 5);

        nodeClient.update("items", "coffee", { quantity: 95 });
        const r2 = await nodeClient.sync();
        assert.equal(r2.pushedAccepted, 1);
        assert.equal(r2.pushedConflicts, 0);
        assert.equal(nodeClient.get<{ quantity: number }>("items", "coffee")?.data.quantity, 95);
        assert.equal(nodeClient.get("items", "coffee")?.version, 6);
        nodeClient.close();

        // 2. Browser AeonBrowserClient
        const browserClient = new AeonBrowserClient({
            serverUrl: "http://127.0.0.1:8080",
            projectId: "proj_conflict_recovery",
            deviceId: "dev_browser",
            token: "tok",
            storage: new MemoryStorageAdapter(),
        });
        await browserClient.create("items", "coffee", { name: "Coffee", quantity: 5 });
        await assert.rejects(
            () => browserClient.create("items", "coffee", { name: "Dup" }),
            /Record already exists/,
        );
        await assert.rejects(
            () => browserClient.create("items", "bad", { _deleted: true }),
            /_deleted/,
        );

        const br1 = await browserClient.sync();
        assert.equal(br1.pushedConflicts, 1);
        assert.equal(await browserClient.getPendingCount(), 0);
        assert.equal((await browserClient.listConflicts()).length, 1);
        assert.equal(await browserClient.clearConflicts(), 1);
        assert.equal((await browserClient.listConflicts()).length, 0);
        assert.equal(
            (await browserClient.get<{ quantity: number }>("items", "coffee"))?.data.quantity,
            100,
        );

        // Concurrent browser updates must serialize cleanly without losing either patch
        await Promise.all([
            browserClient.update("items", "coffee", { quantity: 95 }),
            browserClient.update("items", "coffee", { note: "serialized" }),
        ]);
        const merged = await browserClient.get<{ quantity: number; note: string }>(
            "items",
            "coffee",
        );
        assert.equal(merged?.data.quantity, 95);
        assert.equal(merged?.data.note, "serialized");

        await browserClient.close();
    } finally {
        globalThis.fetch = originalFetch;
        rmSync(dir, { recursive: true, force: true });
    }
});

test("large offline batches split under 1.5 MB limit and NUL/oversized records are rejected", async () => {
    const dir = mkdtempSync(join(tmpdir(), "aeon-large-batch-"));
    const originalFetch = globalThis.fetch;
    const batchSizes: number[] = [];

    globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/v1/sync/push")) {
            const raw = String(init?.body ?? "");
            const byteLen = Buffer.byteLength(raw);
            assert.ok(byteLen <= 1_600_000, `batch exceeded byte budget: ${byteLen}`);
            const body = JSON.parse(raw) as {
                operations: Array<{ operation_id: string }>;
            };
            batchSizes.push(body.operations.length);
            return new Response(
                JSON.stringify({
                    protocol_version: "0.1",
                    outcomes: body.operations.map((op, i) => ({
                        status: "accepted",
                        operation_id: op.operation_id,
                        server_sequence: i + 1,
                        result_version: 1,
                    })),
                }),
                { status: 200, headers: { "content-type": "application/json" } },
            );
        }
        return new Response(
            JSON.stringify({
                protocol_version: "0.1",
                changes: [],
                next_cursor: "c_large",
                has_more: false,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
        );
    }) as typeof fetch;

    try {
        const client = new AeonClient({
            dbPath: join(dir, "large.db"),
            serverUrl: "http://127.0.0.1:8080",
            projectId: "proj_large",
            deviceId: "dev_large",
            token: "tok",
        });

        // NUL character and oversized single record must fail upfront
        assert.throws(
            () => client.create("items", "nul_val", { text: "bad\0value" }),
            /NUL character/,
        );
        assert.throws(
            () => client.create("items", "nul_key", { "bad\0key": "ok" }),
            /NUL character/,
        );
        assert.throws(
            () => client.create("items", "huge", { blob: "a".repeat(1_500_001) }),
            /exceeds/,
        );
        assert.throws(
            () => client.create("items", "broken_emoji", { note: "ok😀".slice(0, 3) }),
            /lone surrogate/,
        );
        assert.throws(() => client.create("items", "a\0b", { ok: true }), /Invalid recordId/);
        // Intact emoji must still be accepted
        client.create("items", "valid_emoji", { note: "ok😀" });

        // 200 records x 12 KB (~2.4 MB total) must split into >= 2 batches and all succeed
        const payload12k = "x".repeat(12_000);
        for (let i = 0; i < 200; i++) {
            client.create("items", `item_${i}`, { blob: payload12k });
        }
        const report = await client.sync();
        assert.equal(report.pushedAccepted, 201);
        assert.equal(client.getPendingCount(), 0);
        assert.ok(batchSizes.length >= 2, `expected multiple batches, got ${batchSizes.length}`);
        client.close();
    } finally {
        globalThis.fetch = originalFetch;
        rmSync(dir, { recursive: true, force: true });
    }
});

test("invalid IDs are rejected upfront and pre-existing bad outbox entries never block valid operations", async () => {
    const dir = mkdtempSync(join(tmpdir(), "aeon-bad-id-"));
    const originalFetch = globalThis.fetch;
    const pushedRecordIds: string[] = [];

    globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/v1/sync/push")) {
            const body = JSON.parse(String(init?.body)) as {
                operations: Array<{ operation_id: string; record_id: string }>;
            };
            for (const op of body.operations) {
                pushedRecordIds.push(op.record_id);
            }
            return new Response(
                JSON.stringify({
                    protocol_version: "0.1",
                    outcomes: body.operations.map((op, i) => ({
                        status: "accepted",
                        operation_id: op.operation_id,
                        server_sequence: i + 1,
                        result_version: 1,
                    })),
                }),
                { status: 200, headers: { "content-type": "application/json" } },
            );
        }
        return new Response(
            JSON.stringify({
                protocol_version: "0.1",
                changes: [],
                next_cursor: "c1",
                has_more: false,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
        );
    }) as typeof fetch;

    try {
        const tooLong = "x".repeat(257);

        // 1. Upfront rejection on Node AeonClient
        assert.throws(
            () =>
                new AeonClient({
                    dbPath: join(dir, "bad.db"),
                    serverUrl: "http://127.0.0.1:8080",
                    projectId: "proj_1",
                    deviceId: " spaced ",
                    token: "tok",
                }),
            /Invalid deviceId/,
        );

        const nodeClient = new AeonClient({
            dbPath: join(dir, "ok.db"),
            serverUrl: "http://127.0.0.1:8080",
            projectId: "proj_1",
            deviceId: "dev_1",
            token: "tok",
        });
        assert.throws(() => nodeClient.create("items", tooLong, { a: 1 }), /Invalid recordId/);
        assert.throws(() => nodeClient.create(" bad ", "id_1", { a: 1 }), /Invalid collection/);
        nodeClient.close();

        // 2. Pre-existing bad outbox entry in Browser storage must be quarantined, not block valid ops
        const mem = new MemoryStorageAdapter();
        await mem.applyLocalWrite(
            {
                collection: "items",
                recordId: tooLong,
                version: 0,
                data: { bad: true },
                deletedAt: null,
                updatedAt: new Date().toISOString(),
            },
            {
                operationId: "0194f2b0-7d1a-7a20-9e3b-7e8f1d4b2a99",
                projectId: "proj_1",
                deviceId: "dev_b",
                collection: "items",
                recordId: tooLong,
                mutation: { type: "create", data: { bad: true } },
                baseVersion: 0,
                schemaVersion: 1,
                status: "pending",
                createdAt: new Date().toISOString(),
            },
        );

        const browserClient = new AeonBrowserClient({
            serverUrl: "http://127.0.0.1:8080",
            projectId: "proj_1",
            deviceId: "dev_b",
            token: "tok",
            storage: mem,
        });
        await assert.rejects(
            () => browserClient.create("items", tooLong, { a: 1 }),
            /Invalid recordId/,
        );
        await browserClient.create("items", "valid_item", { ok: true });

        const report = await browserClient.sync();
        assert.equal(report.pushedRejected, 1);
        assert.equal(report.pushedAccepted, 1);
        assert.deepEqual(pushedRecordIds, ["valid_item"]);
        assert.equal(await browserClient.getPendingCount(), 0);
        await browserClient.close();
    } finally {
        globalThis.fetch = originalFetch;
        rmSync(dir, { recursive: true, force: true });
    }
});
