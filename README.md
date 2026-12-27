<p align="center">
  <img src="assets/logo.svg" alt="AEON Logo" width="88" height="88" />
</p>

<h1 align="center">AEON</h1>

<p align="center">
  <strong>Self-Hostable Local-First Synchronization Engine in Rust</strong><br />
  Offline-first SQLite durability, transactional PostgreSQL idempotency, conflict policies, CLI, TypeScript SDK, and Studio dashboard.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/release-v0.2.0-EA580C?style=flat-square" alt="Release: v0.2.0" />
  <img src="https://img.shields.io/badge/rust-edition%202024-orange?style=flat-square" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/server%20db-PostgreSQL%2016-336791?style=flat-square" alt="PostgreSQL 16" />
  <img src="https://img.shields.io/badge/client%20db-SQLite-003B57?style=flat-square" alt="SQLite" />
  <img src="https://img.shields.io/badge/sdk-TypeScript-3178C6?style=flat-square" alt="TypeScript SDK" />
  <img src="https://img.shields.io/badge/dashboard-AEON%20Studio-18181B?style=flat-square" alt="AEON Studio" />
  <img src="https://img.shields.io/badge/license-MIT-green?style=flat-square" alt="License: MIT" />
</p>

---

**AEON** is an open-source, self-hostable local-first synchronization engine built in Rust. It gives applications (POS, warehouses, field operations, and remote tools) the infrastructure to keep reading and writing data offline in **SQLite** and synchronize safely with **PostgreSQL** when connectivity returns—without lost writes, duplicate transactions, or silent overwrites.

## Table of Contents

- [Why AEON](#why-aeon)
- [Quickstart (5 Minutes)](#quickstart-5-minutes)
- [Running AEON Studio Dashboard](#running-aeon-studio-dashboard)
- [Using the Operator CLI (`aeon-cli`)](#using-the-operator-cli-aeon-cli)
- [Using the TypeScript SDK](#using-the-typescript-sdk)
- [Running the Two-Client Offline Demo](#running-the-two-client-offline-demo)
- [Architecture & Repository Structure](#architecture--repository-structure)
- [HTTP & WebSocket API Reference](#http--websocket-api-reference)
- [Development & Testing](#development--testing)
- [Security & License](#security--license)

---

## Why AEON

Building reliable offline sync from scratch is notoriously error-prone. AEON solves the hard parts out of the box:

1. **Local-first durability:** Local mutations and their outbox entries commit in a single atomic SQLite transaction—writes survive app crashes and restarts.
2. **Idempotent retries:** Every operation carries a stable `operation_id`. If a network drop causes a client retry, PostgreSQL returns the stored outcome without duplicating effects.
3. **Explicit conflict handling:** Stale concurrent updates are detected via `base_version` and handled by configurable policies (`reject_stale` or `last_write_wins` in `aeon-conflict`).
4. **Resumable pull with opaque cursors:** Pulled changes and cursor advancement commit atomically in SQLite so interrupted syncs never skip records.
5. **Simple self-hosting:** One Rust server binary (`aeon-server`) + PostgreSQL 16. No Kafka, Redis, or Kubernetes required.

---

## Quickstart (5 Minutes)

### Prerequisites

- **Rust** (`rustc >= 1.85`, `cargo`)
- **Docker** & **Docker Compose**
- **Node.js 22+** & **pnpm** (for the TypeScript SDK, demo, and Studio dashboard)

### 1. Clone and configure environment

```bash
git clone https://github.com/Fauzzii/AEON.git
cd AEON
cp .env.example .env
```

Default `.env` values work out of the box for local development:

```env
POSTGRES_USER=aeon
POSTGRES_PASSWORD=changeme
POSTGRES_DB=aeon
DATABASE_URL=postgres://aeon:changeme@localhost:5432/aeon
```

### 2. Start PostgreSQL and `aeon-server`

**Option A — Local development (recommended):**

```bash
# Start PostgreSQL 16
docker compose up -d postgres

# Run the sync server (auto-runs PostgreSQL migrations on startup)
cargo run -p aeon-server
```

**Option B — Full Docker stack (PostgreSQL + `aeon-server`):**

```bash
docker compose up -d --build
```

Verify the server is healthy:

```bash
curl http://127.0.0.1:8080/health
# {"status":"ok"}
```

---

## Running AEON Studio Dashboard

**AEON Studio** is the built-in web dashboard for monitoring projects, inspecting the live change feed and JSON payloads, reviewing conflicts, and checking server health.

```bash
pnpm --dir studio install
pnpm --dir studio dev
```

Open **`http://localhost:5173`** in your browser. It connects to `http://127.0.0.1:8080` by default (configurable from the top bar or **Settings** tab).

---

## Using the Operator CLI (`aeon-cli`)

Use `aeon-cli` to provision projects, generate bearer API tokens, and inspect database status without writing manual SQL:

```bash
# Create a new project and generate a one-time API bearer token
cargo run -p aeon-cli -- project create --name "Inventory App"

# Optionally specify a custom project ID
cargo run -p aeon-cli -- project create --id proj_inventory_demo --name "Inventory Demo"

# List all registered projects
cargo run -p aeon-cli -- project list

# Check PostgreSQL connectivity and record/change counts
cargo run -p aeon-cli -- status
```

> Save the printed `api_token` immediately—PostgreSQL only stores its SHA-256 hash.

---

## Using the TypeScript SDK

Build the SDK:

```bash
pnpm --dir sdk install && pnpm --dir sdk build
```

Integrate into a Node.js application:

```ts
import { AeonClient } from "@aeon/sdk";

const client = new AeonClient({
  dbPath: "./local.db",
  serverUrl: "http://127.0.0.1:8080",
  projectId: "proj_inventory_demo",
  deviceId: "device_warehouse",
  token: "your_project_api_token",
});

// Writes commit atomically to local SQLite + outbox (works completely offline)
client.create("inventory_items", "item_laptop", { name: "ThinkPad X1", quantity: 10 });
client.update("inventory_items", "item_laptop", { quantity: 7 });

// Push pending operations and pull remote changes when online
const report = await client.sync();
console.log(report);
```

---

## Running the Two-Client Offline Demo

See offline writes, convergence, and `STALE_BASE_VERSION` conflict detection in action:

1. Ensure PostgreSQL and `aeon-server` are running (see [Quickstart](#quickstart-5-minutes)).
2. Build the SDK and register the demo token:

   ```bash
   pnpm --dir sdk install && pnpm --dir sdk build

   TOKEN_HASH=$(printf 'demo_secret_token' | sha256sum | cut -d' ' -f1)
   docker compose exec postgres psql -U aeon -d aeon -c \
     "INSERT INTO projects (project_id, name, api_token_hash) VALUES ('proj_inventory_demo', 'Inventory Demo', '$TOKEN_HASH') ON CONFLICT DO NOTHING;"
   ```

3. Run the demo:

   ```bash
   node examples/inventory/demo.mjs
   ```

4. Open **AEON Studio** (`http://localhost:5173`) to inspect the resulting project, records, and change feed live.

---

## Architecture & Repository Structure

### Sync Lifecycle

1. **Local Write:** The client updates local SQLite and appends a versioned operation (`operation_id`, `base_version`, payload) to the durable outbox in one transaction.
2. **Push (`POST /v1/sync/push`):** The sync worker sends pending operations. The server authenticates the project/device, enforces idempotency, validates `base_version`, commits accepted changes to PostgreSQL, and broadcasts a WebSocket change hint.
3. **Pull (`GET /v1/sync/pull`):** Clients fetch ordered changes after their last durable opaque cursor and apply both data and cursor updates atomically in SQLite.

### Repository Layout

```text
AEON/
├── Cargo.toml                  # Rust workspace manifest (v0.2.0)
├── Dockerfile                  # Multi-stage release image for aeon-server
├── docker-compose.yml          # Self-hosted PostgreSQL 16 + aeon-server stack
├── .env.example                # Environment variable template
├── assets/
│   └── logo.svg                # AEON vector brand logo
├── crates/
│   ├── aeon-core/              # Pure domain types, operation envelope, invariants
│   ├── aeon-protocol/          # Versioned push/pull schemas & error taxonomy
│   ├── aeon-conflict/          # Conflict resolution policies (reject_stale, last_write_wins)
│   ├── aeon-storage/           # Client SQLite store, migrations, atomic outbox & cursor
│   ├── aeon-sync/              # Rust sync engine, reqwest HTTP transport, backoff & fault tests
│   ├── aeon-server/            # Axum HTTP/WebSocket API, Postgres migrations, auth, admin API
│   └── aeon-cli/               # Operator CLI for project provisioning & status checks
├── sdk/                        # Node.js TypeScript client SDK (node:sqlite)
├── studio/                     # AEON Studio web dashboard (React + Vite + Tailwind)
└── examples/
    └── inventory/              # Two-client offline inventory & conflict demo
```

---

## HTTP & WebSocket API Reference

| Endpoint | Method | Purpose |
|---|---|---|
| `/health` | `GET` | Liveness check (`{"status":"ok"}`) |
| `/ready` | `GET` | Readiness check verifying PostgreSQL connectivity |
| `/v1/sync/push` | `POST` | Submit batched client operations (idempotent, version-checked) |
| `/v1/sync/pull` | `GET` | Fetch ordered changes after an opaque cursor |
| `/v1/sync/ws` | `GET` (WS) | Project-scoped WebSocket stream for low-latency change hints |
| `/v1/admin/overview` | `GET` | Server-wide counts & health metrics for AEON Studio |
| `/v1/admin/projects` | `GET` | List registered projects with record/change summaries |
| `/v1/admin/changes` | `GET` | Inspect recent committed change-log entries & JSON payloads |

### Push Outcome Statuses

| Status | Meaning |
|---|---|
| `accepted` | Operation validated and committed; returns `server_sequence` and `result_version`. |
| `already_accepted` | Duplicate `operation_id` with matching payload; returns stored outcome without re-applying. |
| `conflict` | `base_version` is stale (`STALE_BASE_VERSION`); returns current server version for resolution. |
| `rejected` | Permanent validation, schema, or authorization error (`retryable: false`). |

---

## Development & Testing

```bash
# Format, lint, and run all Rust tests (unit, integration, and fault-injection)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace

# Run TypeScript SDK tests
pnpm --dir sdk test

# Build AEON Studio for production
pnpm --dir studio build
```

---

## Security & License

- **Security:** Authentication and project-scoped authorization are enforced server-side. Operation IDs are bound to a canonical payload hash (`IDEMPOTENCY_KEY_REUSE` on mismatch). Always run production deployments behind TLS termination.
- **License:** Licensed under the [MIT License](LICENSE).
