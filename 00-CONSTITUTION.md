# `00-CONSTITUTION.md` — System Invariants & Design Principles

All specifications, architecture decisions, and code produced for `hostctl` **MUST** obey every rule in this Constitution. Rules are prefixed `CONST-xx` for traceability.

---

## 1. Resource & Runtime Invariants

- **CONST-01 — 1 GB RAM First**: The entire production stack (Linux OS + Caddy + application containers + optional single DB engine + OCI runtime overhead) MUST operate comfortably within **1 vCPU / 1,024 MB RAM / 25 GB SSD**, backed by 1–2 GB swap as emergency headroom only.
- **CONST-02 — Zero Idle Control-Plane Footprint**: `hostctl` MUST NOT run as a permanent always-on daemon consuming memory when no administrator is using the Web UI. CLI commands execute and exit; the Web UI/API runs strictly via **`systemd` socket activation** and exits cleanly after a configurable idle timeout (default `600s`). Active Web UI RSS MUST stay **< 15 MB**.
- **CONST-03 — Never Build on the VPS**: `hostctl` MUST NEVER require Node.js, `pnpm`, `cargo`, `turbo`, or build toolchains on the production VPS. All frontend assets and OCI container images are built in CI (e.g., GitHub Actions) and delivered as immutable artifacts or pre-built static bundles.
- **CONST-04 — Single Self-Contained Binary**: Both the `hostctl` CLI and the Web UI/API (`axum` + SSR templates + HTMX/Alpine/CSS assets) MUST compile into a single Rust binary with zero external runtime asset directories or Node.js build steps.

---

## 2. Source of Truth & Lifecycle Invariants

- **CONST-05 — Manifests Are Authoritative**: The directory layout under `HOSTCTL_ROOT` (default `/opt/host/`) and its JSON manifests (`host.json`, `app.json`, `@networks/*.json`) are the sole source of truth. `@runtime/registry.json` and `@runtime/ports.json` are derived/reconciled state, never independent sources of truth.
- **CONST-06 — Runtime Units Own Container Lifecycles**: `hostctl` MUST generate native systemd user units (`.service`) installed into `~/.config/systemd/user/` whose `ExecStart`/`ExecStop` invoke the configured OCI runtime CLI (`podman` default, `docker` optional) with explicit argument arrays, and MUST delegate start/stop/restart/boot recovery to `systemctl --user`. `hostctl` MUST NOT mix ad-hoc `podman run -d` / `docker run -d` containers that conflict with managed units, and MUST NOT require runtime-specific Quadlet syntax.
- **CONST-07 — Reconciliation Over Blind Imperatives**: Applying changes (`hostctl sync` or `hostctl deploy`) MUST compare desired state (manifests) against actual state (generated systemd units, systemd unit state, OCI runtime containers/networks, Caddy config) and apply only necessary changes idempotently.

---

## 3. Safety & Security Invariants

- **CONST-08 — Zero Raw Caddyfile Injection**: Application manifests MUST NEVER supply arbitrary raw Caddyfile blocks or directives. Caddy configuration MUST be compiled strictly from validated structured fields into a staging file, verified via `caddy validate`, backed up (preserving last known-good config), atomically swapped, and reloaded via `caddy reload`.
- **CONST-09 — Never Execute App-Directory Scripts**: Discovery and deployment MUST NEVER execute shell scripts, binaries, or hooks discovered inside `@statics/*` or `@web-services/*`.
- **CONST-10 — No Shell Interpolation**: All calls to the configured OCI runtime CLI (`podman`/`docker`), `systemctl`, `caddy`, `pg_dump`, `mariadb-dump`, and `tar` MUST use argument arrays (`tokio::process::Command::args(...)`), never `sh -c` string interpolation.
- **CONST-11 — Atomic Writes & Concurrency Locking**: Every state-mutating operation (CLI, Web UI mutation, or CI/CD deploy API) MUST acquire an advisory exclusive lock (`flock` on `@runtime/locks/hostctl.lock`) and write manifests/configs/units via temp-file + `fsync` + atomic `rename`.
- **CONST-12 — Private Services & Databases by Default**: Web services communicate with Caddy over a private OCI bridge network (`public-web`) without publishing host ports unless explicitly opted-in. Database engines (`postgres`, `mariadb`) MUST attach only to internal networks (never `public-web`) and MUST NEVER expose ports `5432` or `3306` to the host.
- **CONST-13 — Destructive Operations Require Explicit Gates**: Removing a database engine, dropping an application database, or restoring a database backup MUST require explicit confirmation (`--yes` + resource name confirmation in CLI; typed confirmation modal + re-auth/CSRF in Web UI) and MUST NOT delete persistent `@data/` volumes automatically on `hostctl remove <app>`.
- **CONST-14 — Secure-by-Default Web UI**: The Web UI MUST bind to `127.0.0.1` (for SSH tunnel access) or remain disabled until explicitly enabled. Public exposure via Caddy requires opt-in configuration with Argon2id password authentication, HTTP-only `SameSite=Lax` cookies, CSRF protection, rate limiting, and optional IP/CIDR allowlists.

---

## 4. Non-Goals (Out of Scope for v1)

- Multi-node clustering, Kubernetes/Swarm orchestration, or distributed consensus.
- On-VPS Git cloning or source-code compilation (buildpacks/Nixpacks).
- Arbitrary Compose YAML execution.
- Exposing raw Linux shell terminals inside the Web UI.
