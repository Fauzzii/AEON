<p align="center">
  <img src="assets/banner.jpg" alt="AEON - Self-Hostable Local-First Synchronization Engine" width="100%" />
</p>

<p align="center">
  <img src="assets/logo.svg" alt="AEON Logo" width="64" height="64" />
</p>

<h1 align="center">AEON</h1>

<p align="center">
  <strong>Self-Hostable Local-First Synchronization Engine in Rust</strong><br />
  Atomic SQLite durability, transactional PostgreSQL idempotency, explicit conflict policies, operator CLI, TypeScript SDK, and AEON Studio dashboard.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/release-v0.3.3-EA580C?style=flat-square" alt="Release: v0.3.3" />
  <img src="https://img.shields.io/badge/rust-edition%202024-orange?style=flat-square" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/server%20db-PostgreSQL%2016-336791?style=flat-square" alt="PostgreSQL 16" />
  <img src="https://img.shields.io/badge/client%20db-SQLite-003B57?style=flat-square" alt="SQLite" />
  <img src="https://img.shields.io/badge/sdk-TypeScript-3178C6?style=flat-square" alt="TypeScript SDK" />
  <img src="https://img.shields.io/badge/dashboard-AEON%20Studio-18181B?style=flat-square" alt="AEON Studio" />
  <img src="https://img.shields.io/badge/license-MIT-green?style=flat-square" alt="License: MIT" />
</p>

---

**AEON** is an open-source, self-hostable local-first synchronization engine built in Rust. It provides the core backend and client infrastructure for applications that must keep reading and writing data **offline** and synchronize safely when connectivity returns—without silently losing data, duplicating transactions, or overwriting concurrent edits.

## Table of Contents

- [Background & Motivation](#background--motivation)
- [Core Guarantees](#core-guarantees)
- [Architecture & How It Works](#architecture--how-it-works)
- [Tech Stack & Repository Structure](#tech-stack--repository-structure)
- [Quickstart (Self-Host in 5 Minutes)](#quickstart-self-host-in-5-minutes)
- [How to Implement AEON in Your Project](#how-to-implement-aeon-in-your-project)
  - [1. Provision a Project & API Token](#1-provision-a-project--api-token)
  - [2. Integrate the TypeScript SDK](#2-integrate-the-typescript-sdk)
  - [3. Modeling Different Domains](#3-modeling-different-domains)
  - [4. Using AEON from Any Language](#4-using-aeon-from-any-language)
- [AEON Studio Dashboard](#aeon-studio-dashboard)
- [Operator CLI (`aeon-cli`)](#operator-cli-aeon-cli)
- [Two-Client Offline Inventory Demo](#two-client-offline-inventory-demo)
- [HTTP & WebSocket API Reference](#http--websocket-api-reference)
- [Configuration Reference](#configuration-reference)
- [Development, Testing & Production Best Practices](#development-testing--production-best-practices)
- [Roadmap](#roadmap)
- [Contributing & License](#contributing--license)

---

## Background & Motivation

Most web and mobile apps are built **online-first**: every button click sends an HTTP request to a remote server and waits for a database commit. That model breaks down in real-world environments where connectivity is intermittent or unreliable:

- **Retail & Point of Sale (POS):** A store cannot stop ringing up customers when the ISP drops.
- **Warehouses & Logistics:** Scanners and stock terminals move through dead zones constantly.
- **Field Operations & Inspections:** Technicians collect reports and measurements in remote areas with zero signal.

When teams bolt on ad-hoc offline caching or custom retry queues, four subtle and dangerous bugs almost always appear:

| Failure Mode | What Happens in Naive Offline Apps | How AEON Solves It |
|---|---|---|
| **Lost writes** | App crashes or closes before queued changes reach the server. | Local data mutation and its outbox entry commit in **one atomic SQLite transaction**. |
| **Duplicate effects** | Server commits a write, response drops on the wire, and client retries—creating duplicate orders/stock deductions. | Every operation has a stable `operation_id` (UUIDv7); PostgreSQL enforces **transactional idempotency** bound to a payload hash. |
| **Silent overwrites** | Two devices edit the same record offline; the later upload blindly clobbers the earlier one using unreliable client clocks. | Server validates **`base_version`** explicitly and applies a deterministic policy (`reject_stale` or `last_write_wins`). |
| **Skipped changes** | Network drops mid-pull; cursor advances without applying all records, leaving clients permanently out of sync. | Pulled changes and the **opaque cursor** commit atomically in a single local SQLite transaction. |

AEON shifts the mental model from *"send HTTP request on every action"* to **local-first**:

```text
Traditional (Online-Only):
  Your App ──HTTP──▶ Backend ──▶ Server DB   (Fails immediately when offline)

With AEON (Local-First):
  Your App ──▶ AEON SDK (Local SQLite + Outbox)   (Instant, works 100% offline)
                     ▲
                     │  Background Sync (Push / Pull / WebSocket Hints)
                     ▼
               aeon-server ──▶ PostgreSQL 16      (Authoritative & Idempotent)
```

---

## Core Guarantees

1. **Local-first by default:** Reads and writes hit local SQLite immediately without waiting for a network round-trip.
2. **Atomic local durability:** Every mutation (`create`, `update`, `delete`) and its outbox record commit together in SQLite WAL mode.
3. **At-least-once delivery with idempotent effects:** Replaying an `operation_id` with the same payload returns `already_accepted` without re-applying; reusing an `operation_id` with a different payload is rejected (`IDEMPOTENCY_KEY_REUSE`).
4. **Resumable pull with opaque cursors:** Interrupted syncs resume cleanly from the last committed cursor without missing or duplicating records.
5. **Explicit version-based conflict detection:** Never trusts client wall-clock timestamps; conflicts are surfaced via `base_version`.
6. **Modular monolith for easy self-hosting:** One Rust server binary (`aeon-server`) and PostgreSQL 16—no Kafka, Redis, or Kubernetes required.

---

## Architecture & How It Works

<p align="center">
  <img src="assets/architecture.jpg" alt="AEON Architecture Diagram" width="100%" />
</p>

### End-to-End Synchronization Flow

1. **Local Write (Offline or Online):**
   Your application writes to `AeonClient` (or `aeon-storage` in Rust). In a single SQLite transaction, AEON updates `local_records` and appends a versioned `OperationEnvelope` (`operation_id`, `collection`, `record_id`, `mutation`, `base_version`) to `outbox_operations`.
2. **Push (`POST /v1/sync/push`):**
   When online, the client sends at most one pending operation per `(collection, record_id)` per batch to `aeon-server` with `Authorization: Bearer <token>` (rebasing subsequent offline edits onto each accepted `result_version`).
   Inside a project-serialized PostgreSQL transaction (`pg_advisory_xact_lock`), the server:
   - Authenticates the project token.
   - Checks `processed_operations` for idempotency (`already_accepted`, stored `conflict`, or `IDEMPOTENCY_KEY_REUSE`).
   - Evaluates `base_version` against `server_records` via `aeon-conflict` (`reject_stale`).
   - Commits the new record version, inserts into `change_log` (assigning a strictly monotonic `server_sequence`), and broadcasts a lightweight change hint to connected WebSocket clients.
3. **Low-Latency Change Hints (`GET /v1/sync/ws`):**
   Connected devices subscribed to the project's WebSocket endpoint receive a hint whenever new changes commit, signaling them to trigger a pull immediately.
4. **Pull (`GET /v1/sync/pull`):**
   The client fetches ordered changes after its last durable opaque cursor and applies both the incoming records and the updated `next_cursor` atomically in SQLite.

---

## Tech Stack & Repository Structure

| Layer | Technology | Role |
|---|---|---|
| Core & Server | Rust (Edition 2024), Tokio, Axum, Serde, SQLx | Sync engine, protocol, conflict policies, HTTP/WS API, CLI |
| Server Storage | PostgreSQL 16 | Authoritative records, idempotency table, ordered change feed |
| Client Storage | SQLite (WAL mode) & IndexedDB | Offline local records, durable outbox, opaque cursor store |
| Client SDK | TypeScript (Node.js & Browser) | Application integration API (`@aeon/sdk` & `@aeon/sdk/browser`) |
| Observability UI | React 19, Vite, Tailwind CSS | **AEON Studio** web dashboard (`@aeon/studio`) |
| Deployment | Docker & Docker Compose | Single-command self-hosting |

```text
AEON/
├── Cargo.toml                  # Rust workspace manifest (v0.3.3)
├── Dockerfile                  # Multi-stage release image for aeon-server
├── docker-compose.yml          # Self-hosted PostgreSQL 16 + aeon-server stack
├── .env.example                # Environment variable template
├── .github/workflows/ci.yml    # Automated Rust & TypeScript CI pipeline
├── assets/
│   ├── banner.jpg              # Project banner
│   ├── architecture.jpg        # System architecture diagram
│   └── logo.svg                # Transparent vector brand logo
├── crates/
│   ├── aeon-core/              # Pure domain types, operation envelope, invariants
│   ├── aeon-protocol/          # Versioned push/pull schemas & error taxonomy
│   ├── aeon-conflict/          # Conflict resolution policies (reject_stale, last_write_wins)
│   ├── aeon-storage/           # Client SQLite store, migrations, atomic outbox & cursor
│   ├── aeon-sync/              # Rust sync engine, reqwest HTTP transport, backoff & fault tests
│   ├── aeon-server/            # Axum HTTP/WS API, Postgres migrations, auth, admin endpoints
│   └── aeon-cli/               # Operator CLI for project provisioning & status checks
├── sdk/                        # Standalone Node.js TypeScript client SDK (@aeon/sdk)
├── studio/                     # AEON Studio web dashboard (@aeon/studio)
└── examples/
    └── inventory/              # Two-client offline inventory & conflict demo
```

---

## Quickstart (Self-Host in 5 Minutes)

### Prerequisites

- **Git**
- **Rust** (`rustc >= 1.89`, `cargo`)
- **Docker** & **Docker Compose**
- **Node.js 22+** & **pnpm** (for the TypeScript SDK, demo, and Studio dashboard)

### 1. Clone and configure `.env`

```bash
git clone https://github.com/Fauzzii/AEON.git
cd AEON
cp .env.example .env
```

Default `.env` values work out of the box locally:

```env
POSTGRES_USER=aeon
POSTGRES_PASSWORD=changeme
POSTGRES_DB=aeon
DATABASE_URL=postgres://aeon:changeme@localhost:5432/aeon
ADMIN_TOKEN=change_this_admin_token
```

### 2. Start PostgreSQL and `aeon-server`

**Option A — Local development (recommended):**

```bash
# Start PostgreSQL 16
docker compose up -d postgres

# Build and start aeon-server (runs PostgreSQL migrations automatically)
cargo run -p aeon-server
```

**Option B — Complete Docker stack (PostgreSQL + `aeon-server`):**

```bash
docker compose up -d --build
```

**Option C — Using Managed PostgreSQL (Supabase, Neon, RDS):**

Skip Docker Postgres and point `DATABASE_URL` in `.env` directly to your PostgreSQL instance (use the Direct or Session Pooler connection string on port `5432`):

```env
DATABASE_URL=postgres://postgres:<password>@db.<project-ref>.supabase.co:5432/postgres?sslmode=require
```

Then run `cargo run -p aeon-server`—AEON will automatically run its PostgreSQL migrations on startup.

### 3. Verify server health

```bash
curl http://127.0.0.1:8080/health
# {"status":"ok"}

curl http://127.0.0.1:8080/ready
# {"status":"ready"}
```

### 4. Start AEON Studio Dashboard

In a second terminal (while `aeon-server` is running):

```bash
pnpm --dir studio install
pnpm --dir studio dev
```

Open **`http://localhost:5173`** in your browser. Studio connects to `http://127.0.0.1:8080` automatically.

---

## How to Implement AEON in Your Project

AEON is **domain-agnostic**—it does not force a fixed business schema. Instead, it uses a **Collection + Record ID + JSON Document** model, so you can plug it into any application that needs offline reliability.

### 1. Provision a Project & API Token

Create a project for your application using `aeon-cli`:

```bash
cargo run -p aeon-cli -- project create --name "Store POS"
```

Example output:

```text
Project created successfully.
  project_id : proj_019b...
  name       : Store POS
  api_token  : aeon_7f3a...

Save this api_token now; only its SHA-256 hash is stored in PostgreSQL.
```

### 2. Integrate the TypeScript SDK

Build the SDK:

```bash
pnpm --dir sdk install && pnpm --dir sdk build
```

Initialize `AeonClient` in your application, read/write locally without waiting for the network, and call `sync()` when online:

```ts
import { AeonClient } from "@aeon/sdk";

const client = new AeonClient({
  dbPath: "./device-local.db",            // Local SQLite file on the device
  serverUrl: "http://127.0.0.1:8080",     // Your self-hosted aeon-server URL
  projectId: "proj_019b...",              // From aeon-cli project create
  deviceId: "pos_register_01",            // Unique ID per physical device
  token: process.env.AEON_API_TOKEN!,     // Project bearer token
});

// 1. Write locally (succeeds immediately even with zero internet)
client.create("inventory_items", "sku_laptop_x1", {
  name: "ThinkPad X1",
  quantity: 10,
  price: 18500000,
});

client.update("inventory_items", "sku_laptop_x1", {
  quantity: 8,
});

// 2. Read locally (instant SQLite query)
const item = client.get("inventory_items", "sku_laptop_x1");
const allItems = client.list("inventory_items");
const pending = client.getPendingCount();

console.log({ item, totalItems: allItems.length, pendingOutbox: pending });

// 3. Synchronize when connectivity is available (manual or automatic via WebSocket)
const report = await client.sync();
console.log("Sync report:", report);

// Or enable real-time WebSocket auto-sync (triggers sync automatically on changes_available)
client.startAutoSync({
  onSync: (r) => console.log("Auto-synced:", r),
  onError: (err) => console.error("Sync error:", err),
});

// 4. Handle conflicts explicitly if another device edited the same record
for (const outcome of report.outcomes) {
  if (outcome.status === "conflict") {
    console.warn(
      `Conflict on op ${outcome.operation_id}: ${outcome.code} (server version: ${outcome.current_version})`,
    );
    // Re-read the latest pulled record and decide whether to retry or notify the user
  }
}
```

#### Browser / Web App Usage (`@aeon/sdk/browser`)

For React, Vue, Next.js, or PWA apps running in the browser, import `AeonBrowserClient` backed by **IndexedDB** with built-in WebSocket auto-sync:

```ts
import { AeonBrowserClient } from "@aeon/sdk/browser";

const browserClient = new AeonBrowserClient({
  dbName: "my_pos_app",
  serverUrl: "http://127.0.0.1:8080",
  projectId: "proj_019b...",
  deviceId: "web_browser_01",
  token: "aeon_your_token",
});

// Works offline in IndexedDB
await browserClient.create("inventory_items", "sku_1", { name: "Scanner", qty: 5 });

// Automatically pulls remote changes whenever another device pushes
browserClient.startAutoSync({
  onSync: (report) => console.log("Synced:", report),
});
```

### 3. Modeling Different Domains

Because AEON stores any JSON object per `(collection, record_id)`, adapting it to your business is straightforward:

- **Point of Sale (POS):**
  - `transactions` collection: `client.create("transactions", "trx_001", { cashier: "andi", total: 45000, items: [...] })`
  - `products` collection: `client.update("products", "sku_coffee", { stock: 19 })`
- **Field Inspection / Surveys:**
  - `inspections` collection: `client.create("inspections", "insp_99", { site: "tower_b", status: "needs_repair", notes: "..." })`
- **Warehouse Inventory:**
  - `inventory_items` & `stock_movements` collections for offline barcode scanning and reconciliation.

> **Tip:** If your organization has another backend (e.g. accounting, reporting, or email notifications), that service can read committed state directly from AEON's PostgreSQL (`server_records` / `change_log`) or listen to `/v1/sync/ws`.

### 4. Using AEON from Any Language

While **Rust** (`aeon-storage` + `aeon-sync`) and **TypeScript/Node.js** (`@aeon/sdk`) provide ready-made client libraries, **any language** (Python, Go, Flutter/Dart, Kotlin, Swift, C#, PHP) can talk to `aeon-server` directly over HTTP/JSON + WebSocket:

**Push operations (`POST /v1/sync/push`):**

```bash
curl -X POST http://127.0.0.1:8080/v1/sync/push \
  -H "Authorization: Bearer <your_api_token>" \
  -H "Content-Type: application/json" \
  -d '{
    "protocol_version": "0.1",
    "operations": [
      {
        "operation_id": "0194f2b0-7d1a-7a20-9e3b-7e8f1d4b2a11",
        "project_id": "proj_inventory_demo",
        "device_id": "device_python_01",
        "client_sequence": 1,
        "collection": "inventory_items",
        "record_id": "item_789",
        "mutation": { "type": "update", "patch": { "quantity": 15 } },
        "base_version": 1,
        "schema_version": 1,
        "created_at": "2026-12-27T09:00:00Z"
      }
    ]
  }'
```

**Pull remote changes (`GET /v1/sync/pull`):**

```bash
curl "http://127.0.0.1:8080/v1/sync/pull?cursor=&limit=100" \
  -H "Authorization: Bearer <your_api_token>"
```

---

## AEON Studio Dashboard

**AEON Studio** is the built-in web dashboard for monitoring your running `aeon-server` and resolving conflicts in real time.

### Features

- **Overview:** Live server health, total projects, active records, committed changes, live time-bucketed **Replication Pipeline** chart (`Changes` vs. `Conflicts`), acceptance rate, and live activity feed.
- **Projects:** Searchable project list with device counts and record counts.
- **Change Feed & Payload Inspector:** Inspect every committed `server_sequence`, `operation_id`, version history sparkline, and syntax-highlighted JSON payload with one-click copy.
- **Conflicts:** Interactive conflict resolution control plane—filter by `all` / `open` / `resolved`, inspect side-by-side **Client Mutation** vs. **Server State** JSON diffs, and resolve conflicts directly with **Keep Server** or **Force Client**.
- **Settings:** Configure the `aeon-server` URL, optional `ADMIN_TOKEN`, auto-refresh toggle (5s interval), and light/dark theme.

### Running AEON Studio

> Make sure `aeon-server` is already running (`http://127.0.0.1:8080`) before opening Studio.

**Development mode (hot reload):**

```bash
# 1. Install dependencies (first time only)
pnpm --dir studio install

# 2. Start Vite dev server
pnpm --dir studio dev
```

Open **`http://localhost:5173`** in your browser.

**Production build & preview:**

```bash
# Build static assets to studio/dist/
pnpm --dir studio build

# Preview the production bundle locally
pnpm --dir studio preview
```

### Connecting to `aeon-server` & Admin Token

- By default, Studio connects to **`http://127.0.0.1:8080`**. You can point it to any remote `aeon-server` URL using the connection bar at the top or the **Settings** tab.
- **Admin authentication (fail-closed by default):** `/v1/admin/*` endpoints reject requests with `401 Unauthorized` unless `ADMIN_TOKEN` is set in `.env` and entered in Studio's **Admin Token** field (sent as `Authorization: Bearer <ADMIN_TOKEN>`). For local-only development without a token, you must explicitly opt in by setting `ALLOW_INSECURE_ADMIN=true` in `.env`.

---

## Operator CLI (`aeon-cli`)

Manage projects and check database health from the terminal without manual SQL:

```bash
# Create a project and print its one-time bearer token
cargo run -p aeon-cli -- project create --name "Warehouse App"

# Create a project with a custom project_id
cargo run -p aeon-cli -- project create --id proj_warehouse --name "Warehouse App"

# List all registered projects
cargo run -p aeon-cli -- project list

# Print PostgreSQL connectivity and counts (projects, devices, records, changes)
cargo run -p aeon-cli -- status

# Override DATABASE_URL via flag
cargo run -p aeon-cli -- --database-url postgres://aeon:changeme@localhost:5432/aeon status
```

---

## Two-Client Offline Inventory Demo

Reproduce offline writes, convergence, and `STALE_BASE_VERSION` conflict detection across two simulated devices:

1. Start PostgreSQL and `aeon-server` (see [Quickstart](#quickstart-self-host-in-5-minutes)).
2. Build the TypeScript SDK and register the demo project token:

   ```bash
   pnpm --dir sdk install && pnpm --dir sdk build

   TOKEN_HASH=$(printf 'demo_secret_token' | sha256sum | cut -d' ' -f1)
   docker compose exec postgres psql -U aeon -d aeon -c \
     "INSERT INTO projects (project_id, name, api_token_hash) VALUES ('proj_inventory_demo', 'Inventory Demo', '$TOKEN_HASH') ON CONFLICT DO NOTHING;"
   ```

3. Run the two-client demo:

   ```bash
   node examples/inventory/demo.mjs
   ```

4. Open **AEON Studio** (`http://localhost:5173`) to inspect the resulting records and change feed live.

---

## HTTP & WebSocket API Reference

### Endpoints

| Endpoint | Method | Auth | Purpose |
|---|---|---|---|
| `/health` | `GET` | None | Liveness probe (`{"status":"ok"}`) |
| `/ready` | `GET` | None | Readiness probe verifying PostgreSQL connectivity |
| `/v1/sync/push` | `POST` | Bearer token | Submit batched client operations (idempotent, version-checked) |
| `/v1/sync/pull` | `GET` | Bearer token | Fetch ordered changes after an opaque cursor (`?cursor=&limit=`) |
| `/v1/sync/ws` | `GET` (WS) | Bearer or `?token=` | Project-scoped WebSocket stream for real-time change hints |
| `/v1/admin/overview` | `GET` | `ADMIN_TOKEN` (required) | Server-wide metrics including open conflict count for AEON Studio |
| `/v1/admin/projects` | `GET` | `ADMIN_TOKEN` (required) | Registered projects with record and change summaries |
| `/v1/admin/changes` | `GET` | `ADMIN_TOKEN` (required) | Recent committed change-log entries and JSON payloads |
| `/v1/admin/conflicts` | `GET` | `ADMIN_TOKEN` (required) | List persisted conflict events (`?status=open\|resolved\|all`) |
| `/v1/admin/conflicts/{id}/resolve` | `POST` | `ADMIN_TOKEN` (required) | Resolve an open conflict (`keep_server` or `force_client`) |

### Push Outcome Statuses

| Status | Meaning |
|---|---|
| `accepted` | Operation validated and committed; returns `server_sequence` and `result_version`. |
| `already_accepted` | Duplicate `operation_id` with matching payload; returns stored outcome without re-applying. |
| `conflict` | `base_version` is stale (`STALE_BASE_VERSION`); returns `current_version` for resolution. |
| `rejected` | Permanent validation, schema, or authorization error (`retryable: false`). |

### Conflict Policies (`aeon-conflict`)

- **`reject_stale` (enforced on `POST /v1/sync/push`):** Rejects any update whose `base_version` does not match the current server version, preventing silent data loss.
- **`last_write_wins` (used by `force_client` conflict resolution):** Applies stored client mutations over the latest server state when an operator explicitly chooses **Force Client** in AEON Studio.

---

## Configuration Reference

| Variable | Required | Default | Description |
|---|---|---|---|
| `DATABASE_URL` | Yes | — | PostgreSQL connection string (e.g. `postgres://aeon:changeme@localhost:5432/aeon`) |
| `BIND_ADDR` | No | `127.0.0.1:8080` | Server listen address (`0.0.0.0:8080` inside Docker) |
| `ADMIN_TOKEN` | Recommended | — | Bearer token required for all `/v1/admin/*` endpoints (fail-closed by default) |
| `ALLOW_INSECURE_ADMIN` | No | `false` | Set `true` only for local dev if you explicitly want `/v1/admin/*` without `ADMIN_TOKEN` |
| `RUST_LOG` | No | `info` | Tracing filter (`info`, `debug`, `aeon_server=debug`) |
| `POSTGRES_USER` | Docker | `aeon` | PostgreSQL username for `docker-compose.yml` |
| `POSTGRES_PASSWORD` | Docker | `changeme` | PostgreSQL password for `docker-compose.yml` |
| `POSTGRES_DB` | Docker | `aeon` | PostgreSQL database name for `docker-compose.yml` |

---

## Development, Testing & Production Best Practices

### Local Verification Commands

```bash
# Rust: format, lint (zero warnings), and run all unit, integration, and fault-injection tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace

# TypeScript SDK tests
pnpm --dir sdk test

# AEON Studio production build
pnpm --dir studio build
```

### Production Best Practices

- **Project-scoped token model (current limitation):** Each project currently uses a single bearer API token with full read/write access to all records in that project. This fits trusted internal devices (POS terminals, warehouse scanners, company tablets) well, but is **not** intended for untrusted public multi-tenant browser users until per-user / row-level auth and selective sync land in a future release.
- **Terminate TLS in front of `aeon-server`:** Always run behind Caddy, Nginx, or a cloud load balancer with HTTPS/WSS.
- **Protect admin endpoints:** Restrict `/v1/admin/*` to internal networks or a reverse proxy with authentication until built-in admin token auth lands.
- **Never commit secrets or local DB files:** Keep `.env`, API tokens, and `*.db` files out of version control.
- **Automate PostgreSQL backups:** Schedule `pg_dump` / WAL archiving and periodically test restore drills.
- **Device-level security:** Local SQLite files are unencrypted by default; rely on OS disk encryption (or SQLCipher) for sensitive client data.

---

## Roadmap

- **`v0.1.0` (Complete):** Core Rust sync engine, Axum/PostgreSQL server, atomic SQLite outbox/cursor, Node.js TypeScript SDK, two-client offline inventory demo, Docker Compose, and CI.
- **`v0.2.0` (Complete):** Full rebrand to **AEON**, Operator CLI (`aeon-cli`), extracted conflict policy crate (`aeon-conflict`), native `reqwest` HTTP sync transport, project-scoped WebSocket change hints (`/v1/sync/ws`), admin observability API + CORS, and **AEON Studio** dashboard.
- **`v0.3.1` (Complete):** Reliability & security hardening—per-record sequential outbox batching and `base_version` rebasing, project-scoped `pg_advisory_xact_lock` serialization, pull guard for pending local writes, idempotent conflict recording, and fail-closed `ADMIN_TOKEN` auth.
- **`v0.3.2` (Complete):** Post-conflict recovery (conflict responses include authoritative `server_data`/`server_deleted` to reconcile local records immediately so subsequent edits never get stuck), monotonic version preservation on offline `delete` → `create`, aligned `rust:1-slim-bookworm` Dockerfile, empty default `ADMIN_TOKEN=` in `.env.example`, and explicit project-token scope documentation.
- **`v0.3.3` (Current Release):** Update/delete against a remotely deleted record now returns a `conflict` (with `server_deleted`) so the device reconciles instead of keeping a stale live record, and Browser SDK local writes are serialized to prevent parallel read-modify-write overwrites.

---

## Contributing & License

### Contributing

1. Fork the repository and create a focused branch (`feat/<name>`, `fix/<name>`, `docs/<name>`).
2. Follow Conventional Commits (e.g. `feat(sync): add outbox batching`, `fix(server): handle empty cursor`).
3. Include tests for failure and edge cases, not only happy paths.
4. Ensure `cargo fmt`, `cargo clippy -- -D warnings`, `cargo test --workspace`, and `pnpm --dir sdk test` pass before opening a PR.

### License

AEON is open-source software licensed under the [MIT License](LICENSE).
