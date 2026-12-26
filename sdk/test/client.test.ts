import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { MnemosyneClient } from "../src/index.js";

test("offline writes persist atomically across restarts", () => {
    const dir = mkdtempSync(join(tmpdir(), "mnemosyne-sdk-"));
    const dbPath = join(dir, "client.db");

    try {
        const client1 = new MnemosyneClient({
            dbPath,
            serverUrl: "http://127.0.0.1:8080",
            projectId: "proj_demo",
            deviceId: "dev_1",
            token: "tok_demo",
        });

        client1.create("inventory_items", "item_1", { name: "Router", quantity: 10 });
        client1.update("inventory_items", "item_1", { quantity: 8 });
        assert.equal(client1.getPendingCount(), 2);
        client1.close();

        // Reopen the same SQLite database
        const client2 = new MnemosyneClient({
            dbPath,
            serverUrl: "http://127.0.0.1:8080",
            projectId: "proj_demo",
            deviceId: "dev_1",
            token: "tok_demo",
        });

        const record = client2.get<{ name: string; quantity: number }>("inventory_items", "item_1");
        assert.deepEqual(record?.data, { name: "Router", quantity: 8 });
        assert.equal(client2.getPendingCount(), 2);
        client2.close();
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});