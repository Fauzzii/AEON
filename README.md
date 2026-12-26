<p align="center">
  <img src="assets/banner.jpg" alt="MNEMOSYNE - Self-Hostable Local-First Synchronization Engine" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/release-v0.1.0-teal?style=flat-square" alt="Release: v0.1.0" />
  <img src="https://img.shields.io/badge/rust-edition%202024-orange?style=flat-square" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/server%20db-PostgreSQL%2016-336791?style=flat-square" alt="PostgreSQL 16" />
  <img src="https://img.shields.io/badge/client%20db-SQLite-003B57?style=flat-square" alt="SQLite" />
  <img src="https://img.shields.io/badge/sdk-TypeScript%20(Node.js)-3178C6?style=flat-square" alt="TypeScript SDK" />
</p>

---

**MNEMOSYNE** is an open-source, self-hostable local-first synchronization engine built in Rust. It provides the core infrastructure for applications that must continue reading and writing data offline and synchronize safely when connectivity returns—without silently losing or duplicating changes.

> **Project Status:** `v0.1.0` vertical slice complete — Rust sync engine, Axum/PostgreSQL server, local SQLite outbox/cursor durability, Node.js TypeScript SDK, two-client offline inventory demo, Dockerfile, and CI.

## Table of Contents

- [Why MNEMOSYNE](#why-mnemosyne)
- [Core Principles and Guarantees](#core-principles-and-guarantees)
- [Architecture](#architecture)
- [Tech Stack and Repository Structure](#tech-stack-and-repository-structure)
- [Prerequisites](#prerequisites)
- [Local Setup](#local-setup)
- [Usage and Development Workflow](#usage-and-development-workflow)
- [Sync Protocol (v0.1)](#sync-protocol-v01)
- [Roadmap](#roadmap)
- [Security and Reliability](#security-and-reliability)
- [Contributing](#contributing)
- [License](#license)

## Why MNEMOSYNE

Applications in retail (POS), warehouses, field operations, and remote environments cannot assume a stable internet connection. Adding naive offline caching often introduces severe bugs once the network recovers:

- **Lost writes** when an application closes before syncing.
- **Duplicate effects** when a request commits on the server, the response drops, and the client retries.
- **Silent overwrites** when two devices edit the same record concurrently while offline.

MNEMOSYNE handles these concerns as reusable infrastructure: the application writes directly to local SQLite, while the engine manages the durable outbox, idempotent retries, conflict detection, and resumable change feeds backed by PostgreSQL.

## Core Principles and Guarantees

1. **Local-first by default:** Local reads and writes commit to SQLite without waiting for a server round-trip.
2. **Atomic local durability:** Every local mutation and its outbox operation record commit in the same SQLite transaction.
3. **At-least-once delivery with idempotent effects:** Clients retry safely with a stable `operation_id`; the server commits the mutation, idempotency record, and change-log entry atomically so replays never duplicate effects.
4. **Resumable pull with opaque cursors:** Pulled changes and the updated cursor commit in a single local transaction, preventing skipped changes after a crash.
5. **Explicit conflict handling:** Stale updates are detected via `base_version` on the server rather than relying on client wall-clock timestamps.
6. **Modular monolith first:** One deployable Rust server and PostgreSQL—no Kafka, Redis, or Kubernetes required for self-hosting.

## Architecture

<p align="center">
  <img src="assets/architecture.jpg" alt="MNEMOSYNE Architecture Diagram" width="100%" />
</p>

### How Synchronization Flows

1. **Local Write:** The client updates its local SQLite database and appends a versioned operation (`operation_id`, `base_version`, payload) to the durable outbox in a single transaction.
2. **Push (`POST /v1/sync/push`):** The sync worker submits bounded batches of pending operations. The server authenticates the project/device, enforces idempotency, validates `base_version`, commits accepted changes to PostgreSQL, and returns per-operation outcomes (`accepted`, `already_accepted`, `conflict`, or `rejected`).
3. **Pull (`GET /v1/sync/pull`):** The client fetches ordered changes after its last durable opaque cursor and applies both the changes and the new cursor atomically in SQLite.

## Tech Stack and Repository Structure

| Layer | Technology | Role |
|---|---|---|
| Core and Server | Rust, Tokio, Axum, Serde, SQLx | Sync engine, protocol, HTTP API |
| Server Storage | PostgreSQL 16 | Authoritative records, idempotency, change feed |
| Client Storage | SQLite | Offline local data, durable outbox, cursor store |
| Client SDK (v0.1) | TypeScript (Node.js first) | Application integration API |
| Self-Hosting | Docker and Docker Compose | Local development and deployment |

```text
MNEMOSYNE/
├── Cargo.toml                  # Rust workspace manifest
├── Dockerfile                  # Multi-stage release image for mnemosyne-server
├── docker-compose.yml          # Self-hosted PostgreSQL + mnemosyne-server stack
├── .env.example                # Environment variable template
├── .github/workflows/ci.yml    # Automated Rust and TypeScript SDK CI pipeline
├── assets/                     # Visual assets for documentation
├── crates/
│   ├── mnemosyne-core/         # Pure domain types, operation envelope, invariants
│   ├── mnemosyne-protocol/     # Push/pull schemas, versioning, error taxonomy
│   ├── mnemosyne-storage/      # Rust client SQLite store, migrations, atomic outbox & cursor
│   ├── mnemosyne-server/       # Axum HTTP API, PostgreSQL migrations, auth, idempotency
│   └── mnemosyne-sync/         # Rust sync engine, backoff, fault-injection tests
├── sdk/                        # Standalone Node.js TypeScript client SDK (node:sqlite)
└── examples/
    └── inventory/              # Two-client offline inventory and conflict demo
```

## Prerequisites

Install and verify the following tools before setting up the repository:

- **Git**
- **Rust toolchain** (`rustc >= 1.85`, `cargo`, `rustfmt`, `clippy`)
- **Docker** and **Docker Compose**
- **SQLite** (`sqlite3`) and **SQLx CLI** (for upcoming database migrations)
- **Node.js LTS** and **pnpm** (for the TypeScript SDK and demo)

Verify your environment:

```bash
rustc --version
cargo --version
docker --version
docker compose version
```

## Local Setup

1. **Clone the repository**

   ```bash
   git clone https://github.com/Fauzzii/MNEMOSYNE.git
   cd MNEMOSYNE
   ```

2. **Create local environment configuration**

   ```bash
   cp .env.example .env
   ```

   Adjust credentials in `.env` if needed. Never commit `.env` to version control.

3. **Start infrastructure via Docker Compose**

   For local Rust development (PostgreSQL only):

   ```bash
   docker compose up -d postgres
   docker compose ps
   ```

   Or to self-host the complete stack (PostgreSQL + `mnemosyne-server`):

   ```bash
   docker compose up -d --build
   ```

   Wait until the `postgres` container reports `healthy`.

4. **Build and verify the Rust workspace**

   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --all-features -- -D warnings
   cargo test --workspace
   ```

## Usage and Development Workflow

### Quickstart: Run the Two-Client Offline Demo

1. Start PostgreSQL and the sync server (or run `docker compose up -d --build`):

   ```bash
   docker compose up -d postgres
   cargo run -p mnemosyne-server
   ```

2. In a second terminal, build the TypeScript SDK and register a demo project token in PostgreSQL:

   ```bash
   pnpm --dir sdk install && pnpm --dir sdk build

   TOKEN_HASH=$(printf 'demo_secret_token' | sha256sum | cut -d' ' -f1)
   docker compose exec postgres psql -U mnemosyne -d mnemosyne -c \
     "INSERT INTO projects (project_id, name, api_token_hash) VALUES ('proj_inventory_demo', 'Inventory Demo', '$TOKEN_HASH') ON CONFLICT DO NOTHING;"
   ```

3. Run the two-client inventory demo (offline writes, sync, convergence, and `STALE_BASE_VERSION` conflict detection):

   ```bash
   node examples/inventory/demo.mjs
   ```

### TypeScript SDK Example

```ts
import { MnemosyneClient } from "@mnemosyne/sdk";

const client = new MnemosyneClient({
  dbPath: "./local.db",
  serverUrl: "http://127.0.0.1:8080",
  projectId: "proj_inventory_demo",
  deviceId: "device_warehouse",
  token: "demo_secret_token",
});

// Writes commit atomically to local SQLite + outbox (works offline)
client.create("inventory_items", "item_laptop", { name: "ThinkPad X1", quantity: 10 });
client.update("inventory_items", "item_laptop", { quantity: 7 });

// Push pending operations and pull remote changes when online
const report = await client.sync();
console.log(report);
```

### Common Commands

```bash
# Fast compile check across all crates
cargo check --workspace

# Run tests for a specific crate
cargo test -p mnemosyne-core
cargo test -p mnemosyne-protocol
cargo test -p mnemosyne-storage
cargo test -p mnemosyne-server
cargo test -p mnemosyne-sync

# Start the local sync server (requires PostgreSQL running)
cargo run -p mnemosyne-server

# Build and test the Node.js TypeScript SDK
pnpm --dir sdk test

# Run the two-client offline inventory demo (with server running)
node examples/inventory/demo.mjs

# Format code
cargo fmt --all

# Inspect PostgreSQL logs or stop local infrastructure
docker compose logs -f postgres
docker compose down
```

### Configuration Guidelines

- Store all secrets and database credentials in `.env` or your secret manager, never in committed files.
- Use `.env.example` strictly for non-sensitive placeholders.
- Keep `mnemosyne-core` free of transport (Axum) and database driver (SQLx) dependencies.

## Sync Protocol (v0.1)

Clients interact with MNEMOSYNE through a versioned HTTP push/pull contract using a collection + JSON document model:

**Push request (`POST /v1/sync/push`):**

```json
{
  "protocol_version": "0.1",
  "operations": [
    {
      "operation_id": "0194f2b0-7d1a-7a20-9e3b-7e8f1d4b2a11",
      "collection": "inventory_items",
      "record_id": "item_789",
      "mutation": { "type": "update", "patch": { "quantity": 15 } },
      "base_version": 8,
      "schema_version": 1
    }
  ]
}
```

**Per-operation server outcomes:**

| Status | Meaning |
|---|---|
| `accepted` | Operation validated and committed; returns `server_sequence` and `result_version`. |
| `already_accepted` | Duplicate `operation_id` with matching payload; returns stored outcome without re-applying. |
| `conflict` | `base_version` is stale (`STALE_BASE_VERSION`); returns current server version for resolution. |
| `rejected` | Permanent validation, schema, or authorization error (`retryable: false`). |

## Roadmap

`v0.1.0` delivers the complete core vertical slice (Rust sync engine, Axum/PostgreSQL server, durable SQLite outbox and cursor, Node.js TypeScript SDK, two-client inventory demo, Docker setup, and CI).

Planned focus areas for `v0.2.0`:

- **Operator CLI (`mnemosyne-cli`):** project and API token provisioning, migration helpers, and backup/restore commands.
- **Native Rust HTTP transport:** production `reqwest`-based `SyncTransport` implementation in `mnemosyne-sync`.
- **Low-latency sync hints:** optional WebSocket notifications backed by the durable pull feed.
- **Expanded conflict policies & browser support:** configurable conflict resolvers (`mnemosyne-conflict`) and a browser-compatible SDK adapter (SQLite WASM / IndexedDB).
- **Studio dashboard:** lightweight operational UI for inspecting devices, pending queues, and conflicts.

## Security and Reliability

- Authentication and project-scoped authorization are enforced server-side; client-supplied project or device identifiers are never trusted as authorization proof.
- Operation IDs are bound to a canonical payload hash and authenticated scope; reusing an `operation_id` with a different payload is rejected (`IDEMPOTENCY_KEY_REUSE`).
- Production deployments must run behind TLS termination with regular PostgreSQL backup and restore drills.
- Local SQLite files are not encrypted by default; client applications remain responsible for device-level security.

## Contributing

Contributions are welcome once the initial workspace milestones stabilize. Please follow these guidelines:

- Keep commits focused and descriptive (for example: `feat(sync): add durable outbox leasing`, `test(storage): cover crash recovery`).
- Include tests for failure paths, not only happy paths.
- Ensure `cargo fmt`, `cargo clippy -- -D warnings`, and `cargo test --workspace` pass before opening a pull request.
- Do not commit secrets, credentials, or local `.env` / `.db` files.

## License

License selection (evaluating permissive options such as MIT or Apache-2.0) is pending finalization. Until a `LICENSE` file is added to this repository, do not assume a specific open-source license grant.
