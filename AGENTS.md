# AGENTS.md — AI Coding Agent Operating Manual

This repository is the **Spec-Driven Development (SDD) Kit** for **`hostctl`** — a standalone Rust VPS management tool (CLI + socket-activated Web UI) for resource-constrained Linux servers (**1 vCPU · 1 GB RAM · 25 GB SSD**) running **Caddy**, **a rootless OCI runtime (Podman default or Docker) + systemd user units**, **named networks**, **optional shared PostgreSQL/MariaDB**, and **Turborepo CI/CD artifact deployments**.

---

## 1. Mandatory Reading Order

Before planning or writing any code, read in this exact order:

1. [00-CONSTITUTION.md](./00-CONSTITUTION.md) — Immutable invariants (`CONST-01`..`CONST-14`) and non-goals.
2. [01-ARCHITECTURE.md](./01-ARCHITECTURE.md) — Crate module structure, socket activation lifecycle, `/opt/host/` tree, and 1 GB RAM budget.
3. [02-GLOSSARY.md](./02-GLOSSARY.md) — Canonical domain terms.
4. Relevant ADRs in [adr/](./adr/) (`ADR-001`..`ADR-007`).
5. Target phase guide in [phases/](./phases/) (`PHASE-0`..`PHASE-6`) and its linked [specs/](./specs/) and [schemas/](./schemas/).

---

## 2. Non-Negotiable Engineering Rules

- **Spec-First**: Never invent manifest fields, CLI flags, exit codes, HTTP endpoints, or runtime/Caddy behaviors not defined in `specs/` and `schemas/`. If a requirement needs changing, update the spec/schema first.
- **Zero Idle Control-Plane Footprint (`CONST-02`)**: Do NOT build an always-on daemon. The Axum Web UI runs via `systemd --user` socket activation (`hostctl-ui.socket`) and shuts down after idle timeout (`SPEC-08.R2`).
- **Single Self-Contained Rust Binary (`CONST-04`, `ADR-001`, `ADR-003`)**: CLI (`clap`) + Web UI (`axum` + `askama` SSR + embedded HTMX + `@alpinejs/csp` + CSS) compile into one Rust binary. Zero Node.js/npm build steps.
- **Runtime Units Own Containers (`CONST-06`)**: Generate native systemd user units (`.service`) that invoke the configured OCI runtime CLI (`podman` default, `docker` optional) with explicit argument arrays, and control them via `systemctl --user`. Never mix ad-hoc runtime lifecycle management with managed units, and never require Podman-specific Quadlet syntax.
- **No Raw Caddy Injection (`CONST-08`, `ADR-005`)**: Compile `routes.caddy` strictly from validated structured manifest fields; stage to `.tmp`, validate with `caddy validate`, preserve `routes.caddy.bak`, atomically rename, and run `caddy reload`.
- **No Shell Interpolation (`CONST-10`)**: Always invoke the configured OCI runtime (`podman`/`docker`), `systemctl`, `caddy`, `pg_dump`, `mariadb-dump`, and `tar` with explicit argument arrays (`Command::args`), never `sh -c`.
- **Never Execute App Scripts (`CONST-09`)**: Never execute scripts or binaries found inside `@statics/*` or `@web-services/*`.
- **Atomic Writes & Locking (`CONST-11`)**: Acquire `flock` on `@runtime/locks/hostctl.lock` before mutations and write state/config files via temp-file + `fsync` + atomic `rename`.
- **Safe Secrets & Destructive Gates (`CONST-12`, `CONST-13`, `CONST-14`)**: Keep DBs off `public-web`; write `.env`/auth files with `0600` permissions; require `--yes --confirm <name>` (or typed UI confirmation) for `db drop`/`db restore`; enforce Argon2id + HTTP-only cookies + CSRF + Zip/Tar Slip checks.

---

## 3. Phase-by-Phase Execution Workflow

Implement phases strictly in order. Do **not** skip ahead before the current phase's Verification Gate passes:

1. [PHASE-0: Foundation & Bootstrap](./phases/PHASE-0-foundation-and-bootstrap.md)
2. [PHASE-1: Manifests & Discovery](./phases/PHASE-1-manifests-and-discovery.md)
3. [PHASE-2: Networks & OCI Runtime](./phases/PHASE-2-networks-and-runtime.md)
4. [PHASE-3: Caddy Routing & Statics](./phases/PHASE-3-caddy-routing-and-statics.md)
5. [PHASE-4: Databases & Backups](./phases/PHASE-4-databases-and-backups.md)
6. [PHASE-5: Web UI, Auth & SSE](./phases/PHASE-5-webui-auth-and-sse.md)
7. [PHASE-6: CI/CD, Hardening & Release](./phases/PHASE-6-cicd-hardening-and-release.md)

---

## 4. Verification Requirements

Every PR or phase completion MUST satisfy [verification/TEST-STRATEGY.md](./verification/TEST-STRATEGY.md), [verification/RESOURCE-BUDGET.md](./verification/RESOURCE-BUDGET.md), and [verification/ACCEPTANCE-CHECKLIST.md](./verification/ACCEPTANCE-CHECKLIST.md):

- **Unit & Conflict Tests**: `cargo test --lib` (must pass cross-platform without an OCI runtime via mocked `ContainerRuntimeCli`, `SystemdUserCli`, and `CaddyCli` traits).
- **Golden Snapshot Tests**: `cargo test --test snapshots` (deterministic runtime unit and `routes.caddy` output, for both Podman and Docker).
- **Schema Parity**: Rust `serde` structs and custom validators MUST stay 1:1 aligned with `schemas/*.schema.json`.
- **Resource Ceilings**: Stripped binary `<= 15 MB`; active Web UI RSS `< 15 MB`; idle Web UI RSS `0 MB`.
