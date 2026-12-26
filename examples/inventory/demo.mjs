import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { MnemosyneClient } from "../../sdk/dist/src/index.js";

const SERVER_URL = process.env.SERVER_URL ?? "http://127.0.0.1:8080";
const PROJECT_ID = process.env.PROJECT_ID ?? "proj_inventory_demo";
const API_TOKEN = process.env.API_TOKEN ?? "demo_secret_token";

const tmpDir = mkdtempSync(join(tmpdir(), "mnemosyne-demo-"));
const warehouseDb = join(tmpDir, "warehouse.db");
const cashierDb = join(tmpDir, "cashier.db");

const warehouse = new MnemosyneClient({
    dbPath: warehouseDb,
    serverUrl: SERVER_URL,
    projectId: PROJECT_ID,
    deviceId: "device_warehouse",
    token: API_TOKEN,
});

const cashier = new MnemosyneClient({
    dbPath: cashierDb,
    serverUrl: SERVER_URL,
    projectId: PROJECT_ID,
    deviceId: "device_cashier",
    token: API_TOKEN,
});

try {
    console.log("=== 1. Offline writes on Warehouse device ===");
    warehouse.create("inventory_items", "item_laptop", { name: "ThinkPad X1", quantity: 10 });
    warehouse.create("inventory_items", "item_mouse", { name: "MX Master", quantity: 25 });
    console.log("Warehouse pending outbox:", warehouse.getPendingCount());

    console.log("\n=== 2. Warehouse syncs to server; Cashier pulls ===");
    const wSync1 = await warehouse.sync();
    console.log("Warehouse sync:", {
        accepted: wSync1.pushedAccepted,
        pulled: wSync1.pulledChanges,
    });

    const cSync1 = await cashier.sync();
    console.log("Cashier sync:", { pulled: cSync1.pulledChanges });
    console.log("Cashier local items:", cashier.list("inventory_items").map((r) => ({ id: r.recordId, version: r.version, ...r.data })));

    console.log("\n=== 3. Cashier sells 3 laptops offline -> syncs -> Warehouse converges ===");
    cashier.update("inventory_items", "item_laptop", { quantity: 7 });
    await cashier.sync();
    await warehouse.sync();
    console.log("Warehouse laptop after sync:", warehouse.get("inventory_items", "item_laptop"));

    console.log("\n=== 4. Concurrent offline edits -> server detects STALE_BASE_VERSION conflict ===");
    // Both devices are currently at version 2.
    warehouse.update("inventory_items", "item_laptop", { quantity: 5 });
    cashier.update("inventory_items", "item_laptop", { quantity: 4 });

    const wSync3 = await warehouse.sync();
    console.log("Warehouse push (first wins):", { accepted: wSync3.pushedAccepted });

    const cSync3 = await cashier.sync();
    console.log("Cashier push (stale detected):", {
        conflicts: cSync3.pushedConflicts,
        outcomes: cSync3.outcomes,
    });
    console.log("Final converged laptop on Cashier:", cashier.get("inventory_items", "item_laptop"));
} finally {
    warehouse.close();
    cashier.close();
    rmSync(tmpDir, { recursive: true, force: true });
}