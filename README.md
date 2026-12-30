<p align="center">
  <img src="website/public/logo.svg" alt="hostctl logo" width="84" height="84" />
</p>

# `hostctl` — Lightweight VPS Management for Resource-Constrained Servers

**`hostctl`** is a single-binary Rust tool that gives you a CLI and web dashboard to manage applications on a minimal Linux VPS (1 vCPU · 1 GB RAM · 25 GB SSD), with rootless Podman by default or rootless Docker. Think of it as a lightweight, self-hosted alternative to cloud PaaS platforms — built for bare metal VPS servers that can't afford Kubernetes or heavyweight containers.

---

## The Problem It Solves

Deploying and managing web applications on a $5/month VPS is surprisingly hard because:

1. **Traditional tools are too heavy**: Docker Compose + Traefik + Portainer + databases easily eat 500MB+ RAM.
2. **No built-in multi-tenant security**: Apps can accidentally access each other's data.
3. **Manual config drift**: Hand-editing Caddyfiles and ad-hoc container runtime commands leads to inconsistency.
4. **Zero idle memory**: Even when no one's using the admin UI, it still consumes precious RAM.

**`hostctl` solves all of these** with a different philosophy:

---

## Key Ideas

### 1. Zero Idle Footprint (1 GB Rule)

The web UI doesn't run at startup — it uses **systemd socket activation**. A tiny socket listener wakes up the `hostctl` web server **only when you connect** (via browser or SSH tunnel), serves your request, and exits when idle. Result: **0 MB RAM used when nobody's managing the server**.

```
Browser → SSH Tunnel → hostctl UI (spawned on-demand)
                           ↓
                Your app container still runs
```

### 2. Everything is Declarative Manifests

Instead of imperative commands, you describe your stack in JSON:

- `app.json` — Define an app (static site or container service)
- `@networks/*.json` — Define OCI bridge networks (Podman or Docker)
- `@infrastructure/databases/` — Optional PostgreSQL or MariaDB

`hostctl` reconciles these manifests against reality: generates native systemd user units for the configured OCI runtime, configures Caddy, and keeps everything in sync.

### 3. Single Self-Contained Binary

No Node.js, no npm, no external assets. The entire CLI + web UI compiles into one ~5MB Rust binary. Deploys from CI via `tar.gz` artifacts or OCI images pulled from GitHub Container Registry.

### 4. Safe, Structured Routing

Never hand-inject Caddy configuration. `hostctl` compiles a **bounded DSL** from your `app.json`:

```json
{
  "domains": ["example.com", "www.example.com"],
  "wwwRedirect": true,
  "spa": true,
  "compression": "zstd"
}
```

→ Safely generates `routes.caddy` → validated → atomically swapped → Caddy reloaded.

### 5. Runtime-Agnostic systemd Units

Containers are managed via **native systemd user units** that invoke the configured OCI runtime (`podman` by default, or rootless `docker` via `runtime.kind` in `@config/host.json`), not ad-hoc runtime commands. This gives you:

- Proper restart policies
- Resource limits (`MemoryMax`)
- Journald integration
- Dependency ordering

---

## Quick Start (High-Level)

```bash
# Install (one shell script, no build tools needed)
curl -fsSL https://hostctl.dev/install.sh | sh

# Or install directly from GitHub
curl -fsSL https://raw.githubusercontent.com/ccanokwuru/hostctl-sdd/main/scripts/install-vps.sh | sh

# Bootstrap a new VPS (creates /opt/host layout)
hostctl system init

# Deploy a static site (CI builds → pushes to GitHub Container Registry)
# CI: ghcr.io/your-app:abc123 -> rsync to /opt/host/@statics/app/releases/abc123
hostctl deploy static app-name

# Deploy a container service
hostctl deploy service api --image ghcr.io/api:v1.2.3

# Open the web UI (SSH tunnel)
ssh -L 9090:127.0.0.1:9090 vps
# Then visit http://127.0.0.1:9090 in your browser
```

---

## Run in a Container (OCI-Agnostic)

The root `Dockerfile` + `docker-entrypoint.sh` build the single `hostctl` binary (CLI + embedded Web UI) and run with any OCI-compatible builder/runtime (Docker, Podman, Buildah, nerdctl, Kaniko). The recipe uses fully qualified base images (`rust:1-bookworm`, `debian:bookworm-slim`) and no BuildKit-only syntax.

```bash
# Build (Docker or Podman — same image)
docker build -t hostctl:local .
# or: podman build -t hostctl:local .

# Run the Web UI (publishes 127.0.0.1:9090 on the host; first boot runs `hostctl system init`)
docker run --rm -p 127.0.0.1:9090:9090 \
  -e HOSTCTL_ADMIN_USER=admin -e HOSTCTL_ADMIN_PASSWORD='change-me-now' \
  -v hostctl-data:/opt/host hostctl:local

# Or run any CLI subcommand directly
docker run --rm -v hostctl-data:/opt/host hostctl:local doctor --json
```

Open `http://127.0.0.1:9090` (or use first-run `/setup` if no admin env vars were supplied). The image runs as non-root UID/GID `10001:10001`, persists state in the `/opt/host` volume (`HOSTCTL_ROOT`), ships an `/api/v1/health` healthcheck, and sets OCI `org.opencontainers.image.*` labels. Because `SPEC-01.R4` restricts `ui serve` to `127.0.0.1`, the entrypoint binds it to an internal loopback port and uses `socat` to forward the published port — no host-network mode required.

| Variable | Default | Purpose |
| :--- | :--- | :--- |
| `HOSTCTL_ROOT` | `/opt/host` | Host root directory (mount a volume here) |
| `HOSTCTL_ACME_EMAIL` | `admin@example.com` | ACME email used by first-boot `hostctl system init` |
| `HOSTCTL_UI_PORT` | `9090` | Port exposed by the container proxy |
| `HOSTCTL_UI_INTERNAL_PORT` | `9091` | Loopback port bound by `hostctl ui serve` |
| `HOSTCTL_UI_IDLE_TIMEOUT` | `0` | Idle shutdown seconds (`0` disables auto-exit in the container) |
| `HOSTCTL_ADMIN_USER` / `HOSTCTL_ADMIN_PASSWORD` | — | Optional first-run admin bootstrap (remove the password afterwards) |
| `RUST_LOG` | `hostctl=info` | Logging filter |

The image packages hostctl only: host-level operations that need `systemd --user`, rootless Podman/Docker, Caddy, or `ufw` still require a Linux host with those prerequisites. In particular, inside the container the Web UI's **System** page shows expected failures: `doctor` reports missing `podman`/`systemctl`/`loginctl`/`sysctl`/`ufw`/`journald`, and `system sync` stages the registry/routes but fails Caddy validation with `Failed to run podman exec for caddy validate: No such file or directory (os error 2)` because the container has no runtime CLI or `hostctl-caddy` container. This is also expected when booting the container from Windows Podman or Docker Desktop; use the native Linux binary for host operations. `Dockerfile.api` remains the reference build recipe for the Turborepo API service and is likewise builder-agnostic.

---

## Architecture Overview

```
┌─────────────────┐
│  GitHub Actions │  →  Builds → OCI Image / tarball artifacts
└────────┬────────┘                ↑
         │ deploy API / SSH         │
         ▼                          │
┌──────────────────────┐            │
│   hostctl (15 MB)    │───────────►│
│   CLI + Web UI       │            │  (Atomic reads/writes)
│   Socket-activated   │            │
└──────────────────────┘            │
         │                            │
         ├─ Runtime units → systemd  │→ Container Lifecycle
         ├─ Caddy config → reload    │
         └─ Registry derivation      │
                                      │
┌──────────────────────┐             │
│  OCI runtime       │◄─────────────┘
│  (Podman or Docker)│
└────────────────────┘
         │
         ├─ @statics/  → Caddy serves directly
         ├─ @web-services/ → HTTP reverse proxy via Caddy
         └─ @infrastructure/ → DB engines (postgres/mariadb)
```

---

## Repository Structure

This repository is the **Spec-Driven Development (SDD) Kit** — a complete blueprint for building and deploying `hostctl`. It contains:

| Directory | Purpose |
|-----------|---------|
| `00-CONSTITUTION.md` | Immutable architectural rules (`CONST-01`..`CONST-14`) |
| `01-ARCHITECTURE.md` | System design, component boundaries, 1 GB RAM budget |
| `specs/*.md` | 13 normative specifications (e.g., how reconciliation works) |
| `schemas/*.schema.json` | JSON Schemas defining manifest contracts |
| `phases/PHASE-X-*.md` | Ordered implementation roadmap |
| `adr/ADR-001..ADR-009` | Architecture Decision Records explaining trade-offs |
| `Dockerfile`, `docker-entrypoint.sh` | OCI-agnostic container image for the CLI and embedded Web UI |

**Status**: Specifications complete. Phases 0–5 implemented; Phase 6 (CI/CD, hardening & release) remaining.

---

## Why Rust?

- **No runtime overhead**: Single binary, no GC or JIT
- **Memory safety**: Prevent accidental memory leaks in a 1 GB environment
- **Deterministic builds**: Reproducible, auditable binaries
- **Async I/O**: Efficient for concurrent container management

---

## Target Audience

- **VPS owners** on $5 DigitalOcean, Linode, Vultr, Hetzner servers
- **Developers** who want to self-host without Kubernetes complexity
- **Security-conscious operators** who value declarative, auditable state
- **Resource-constrained environments** (1GB RAM is the target ceiling)

---

## Lightweight Mail Server (UwUMail)

`hostctl mail install <name> --hostname <fqdn> --domain <domain>...` installs a first-class
[UwUMail](https://github.com/minifyx/uwumail-server) workload under `@infrastructure/mail/<name>/`
(`SPEC-12`, `ADR-008`):

- Validated manifest (`type: "mail"`, `engine: "uwumail"`) rendered into a deterministic read-only
  `config.toml`; UwUMail's own HTTP listeners are disabled and Caddy proxies the web/ACME routes to
  its internal `proxyPort`.
- Runtime-agnostic systemd user unit with fixed SMTP/IMAP ports `25/587/465/993` (+ optional
  ManageSieve `4190`), `--memory`/`--cpus` limits, and container hardening.
- Caddy routes for `hostname`, `mta-sts.<domain>`, `autoconfig.<domain>`, and
  `autodiscover.<domain>`.
- `hostctl mail list` lists discovered mail manifests. Only one enabled mail server is allowed per
  host because mail host ports are fixed.
- Host prerequisites: sysctl `net.ipv4.ip_unprivileged_port_start <= 25`, firewall TCP
  `25/465/587/993` (+ `4190`), provider firewall, PTR/rDNS, and MX/SPF/DKIM/DMARC/MTA-STS DNS
  records. Back up `@data/mail/<name>/` while the container is stopped.

## Declarative Extensions

`hostctl` supports data-only extensions under `@extensions/<name>/extension.json` (`SPEC-13`,
`ADR-009`):

- Extensions are schema-validated **service templates** (`kind: "service-template"`) describing an
  image, internal port, networks, health check, resource limits, headers, and env filename.
- They cannot carry commands, mounts, scripts, env values, or raw Caddy directives, preserving the
  no-shell-interpolation, no-script-execution, and structured-routing invariants.
- `hostctl ext list` lists available templates. `hostctl ext apply <extension> <name>
  [--domain <domain>]... [--image <ref>]` validates conflicts before writing and materializes a
  normal `@web-services/<name>/app.json` plus a `0600` empty env file when missing. Run
  `hostctl sync` afterward as usual; later edits to an extension never retroactively change
  existing services.
- Extension summaries are included in `@runtime/registry.json` and `GET /api/v1/status`.

## Contributing

See [AGENTS.md](./AGENTS.md) for the development workflow. This is a spec-first project: never implement a feature without reading the corresponding specification first.

---

## License

MIT — Build your own lightweight PaaS.