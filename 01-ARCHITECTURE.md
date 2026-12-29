# `01-ARCHITECTURE.md` — System Architecture & Resource Blueprint

## 1. System Context

`hostctl` acts as a lightweight, self-hosted PaaS control plane on a single Linux VPS. It bridges **CI/CD artifact producers** (e.g., GitHub Actions building a Turborepo monorepo) and **local runtime primitives** (a rootless OCI runtime — Podman by default or Docker — systemd user units, Caddy, PostgreSQL/MariaDB).

```mermaid
flowchart LR
    Dev["Administrator<br/>(Browser / SSH)"] -->|HTTPS 443| Caddy["Caddy Edge Container<br/>(public-web network)"]
    Dev -->|SSH Tunnel / CLI| Hostctl["hostctl Binary<br/>(CLI + Socket-Activated Web UI)"]
    CI["GitHub Actions / CI<br/>(Turborepo + pnpm deploy)"] -->|GHCR OCI Image| Runtime["Rootless OCI Runtime<br/>(Podman or Docker + systemd --user)"]
    CI -->|Bearer Deploy API / SSH| Hostctl
    Hostctl -->|Generates .caddy + reload| Caddy
    Hostctl -->|Generates native systemd units<br/>(runtime-agnostic)| Runtime
    Caddy -->|Static files ro| Statics["@statics/<app>/current"]
    Caddy -->|HTTP reverse_proxy| Svc["@web-services/*<br/>(api, auth, billing)"]
    Svc -->|Internal DB network| DB["@infrastructure/databases/<br/>(postgres or mariadb)"]
```

---

## 2. Internal Component Architecture (`hostctl` Crate)

`hostctl` uses a shared `HostContext` and modular domain managers rather than monolithic command handlers, so **both the CLI (`clap`) and the Web UI/API (`axum`) invoke the exact same validated manager layer**.

```text
hostctl/
├── src/
│   ├── main.rs                # Entrypoint: dispatches CLI vs `ui serve` (FD activation)
│   ├── cli/                   # clap subcommands (apps, networks, databases, routes, infra, ui)
│   ├── core/                  # HostContext, host.json config, flock locking, atomic fs, errors
│   ├── discovery/             # Scanner for @statics, @web-services, @infrastructure, @networks
│   ├── manifest/              # Serde models + validation rules matching schemas/*.schema.json
│   ├── registry/              # Derived registry.json builder & release history tracker
│   ├── networking/            # Named network manager & optional port allocator (ports.json)
│   ├── units/                 # Native systemd user unit renderer (runtime-agnostic) + diff engine
│   ├── routing/               # Structured Caddy DSL compiler + caddy validate/reload adapter
│   ├── database/              # Postgres 17 & MariaDB 11.4 lifecycle, roles/DBs, backup/restore
│   ├── runtime/               # OCI runtime abstraction: RuntimeKind/Runtime, ContainerRuntimeCli, SystemdUserCli + Podman/Docker/mocks
│   ├── deploy/                # Orchestrator: static tarball atomic symlink swap + OCI rollout + rollback
│   ├── security/              # Argon2id passwords, HMAC/signed sessions, CSRF, scoped CI tokens, .env masking
│   └── web/                   # Axum router, socket activation, idle shutdown, Askama/Maud SSR + HTMX + SSE
└── tests/                     # Unit, golden-file snapshot, and OCI runtime integration tests
```

---

## 3. Socket-Activated Web UI Lifecycle

To honor `CONST-02` (0 MB idle footprint), the Web UI is NOT an always-running daemon:

```mermaid
sequenceDiagram
    participant Client as Browser / Caddy / SSH Tunnel
    participant Systemd as systemd --user (hostctl-ui.socket)
    participant Binary as hostctl ui serve (Axum)
    participant Timer as Idle Watchdog

    Note over Systemd: Listening on 127.0.0.1:9090 (0 MB hostctl RAM)
    Client->>Systemd: HTTP Request arrives
    Systemd->>Binary: Spawns hostctl ui serve passing FD 3 (SD_LISTEN_FDS=1)
    Binary->>Timer: Start idle countdown (e.g. 600s)
    Binary->>Client: Serve SSR HTML / HTMX / API response
    Note over Binary,Timer: Timer resets on every request; paused during SSE log streams or active deploys
    Timer-->>Binary: Idle timeout reached (no active requests/SSE/locks)
    Binary-->>Systemd: Graceful exit (0) — RAM returns to 0 MB
```

---

## 4. Canonical VPS Directory Layout (`HOSTCTL_ROOT`)

Default root is `/opt/host` (owned by the rootless `deploy` user) or `$HOME/host`, configurable via `--root` or `HOSTCTL_ROOT`.

```text
/opt/host/
├── @statics/
│   └── <app-name>/
│       ├── app.json                 # StaticApp manifest
│       ├── releases/                # Timestamped/SHA release directories (keep last N)
│       │   └── 20261210-150000-a1b2c3d/
│       └── current -> releases/...  # Atomic symlink mounted by Caddy at /srv/sites/<app-name>
│
├── @web-services/
│   └── <svc-name>/
│       ├── app.json                 # WebService manifest
│       ├── deployment.env           # Mode 0600 secrets/env vars
│       └── releases.json            # Last N deployed image SHA tags for rollback
│
├── @infrastructure/
│   └── databases/
│       ├── postgres/
│       │   ├── app.json             # DatabaseEngine manifest (postgres 17)
│       │   └── deployment.env       # Superuser password (mode 0600)
│       └── mariadb/
│           ├── app.json             # DatabaseEngine manifest (mariadb 11.4)
│           └── deployment.env
│
├── @networks/
│   ├── public-web.json              # External edge + HTTP services
│   ├── database.json                # Internal-only DB clients + DB engines
│   └── internal.json                # Internal-only service-to-service mesh
│
├── @config/
│   ├── host.json                    # Global hostctl settings (root, ACME email, UI, limits)
│   ├── Caddyfile                    # Base Caddyfile importing generated/*.caddy
│   ├── generated/
│   │   ├── routes.caddy             # Active compiled routes (written atomically)
│   │   └── routes.caddy.bak         # Last known-good routes for instant fallback
│   └── auth/
│       ├── users.json               # Argon2id hashed admin credentials
│       └── tokens.json              # SHA-256 hashed scoped CI/CD deploy tokens
│
├── @data/
│   ├── caddy/                       # Persistent ACME certs & Caddy state
│   ├── caddy-config/                # Caddy runtime config dir
│   ├── postgres/                    # Persistent PostgreSQL volume/data
│   ├── mariadb/                     # Persistent MariaDB volume/data
│   └── backups/
│       ├── postgres/                # *.sql.gz + metadata
│       └── mariadb/                 # *.sql.gz + metadata
│
├── @runtime/
│   ├── registry.json                # Derived index of all discovered resources
│   ├── ports.json                   # Optional host-port allocations (31000–31999)
│   ├── databases.json               # Provisioned per-app databases & roles metadata
│   └── locks/
│       └── hostctl.lock             # Advisory flock file
│
├── @units/                          # Generated systemd user unit staging mirror installed to ~/.config/systemd/user/
│   ├── networks/                    # hostctl-net-<name>.service
│   ├── volumes/                     # reserved for runtime volume units
│   └── services/                    # hostctl-caddy.service, hostctl-svc-<name>.service, hostctl-db-<engine>.service
│
└── bin/
    └── hostctl                      # Compiled Rust binary
```

---

## 5. Target 1 GB RAM Production Budget

| Component | Target RAM | Enforced Limit (`MemoryMax` / Flags) | Notes |
| :--- | :---: | :---: | :--- |
| Linux OS + systemd + journald | ~240 MB | Journald capped at 100 MB disk | Base Ubuntu 24.04 minimal |
| Rootless OCI runtime + conmon overhead | ~55 MB | — | Podman (default) or rootless Docker; minimal containers = minimal conmon |
| Caddy (`caddy:2-alpine`) | ~40 MB | `64M` container limit | Serves all `@statics` + TLS + reverse proxy |
| Primary Web Service (e.g. Hono/Node) | ~160 MB | `192M` container limit (`--max-old-space-size=160`) | Single runtime container |
| Optional Shared DB (Postgres 17 OR MariaDB) | ~160 MB | `256M` container limit (`shared_buffers=96MB`) | Only 1 DB engine enabled by default on 1 GB VPS |
| `hostctl` CLI / Web UI (when active) | 0 MB idle / ~10 MB active | `< 15 MB` RSS | Socket-activated, auto-exits when idle |
| **Emergency Headroom** | **~350+ MB** | **1–2 GB Swapfile (`vm.swappiness=10`)** | Absorbs spikes & rolling restarts |
