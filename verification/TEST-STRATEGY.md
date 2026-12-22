# Test & Verification Strategy (`TEST-STRATEGY.md`)

This document defines the four verification tiers required across Phases 0–6.

---

## 1. Tier 1 — Unit & Property Tests (`cargo test --lib`)
- **No Linux container runtime required** (runs on Windows, macOS, or Linux).
- Covers:
  - Serde manifest parsing + validation parity against `schemas/*.schema.json`.
  - Cross-manifest conflict detection (`SPEC-02.R4..R9`).
  - Path traversal, Tar/Zip Slip, and Caddy header-injection rejection.
  - Port allocator determinism (`31000..=31999`) & release retention pruning.
  - Argon2id verification, session HMAC, CSRF checks, rate limiter, and constant-time token matching.
  - Mocked `ContainerRuntimeCli`, `SystemdUserCli`, and `CaddyCli` behavior for reconciliation diffing and auto-rollback.

## 2. Tier 2 — Golden-File Snapshot Tests (`cargo test --test snapshots`)
- Asserts byte-for-byte deterministic generation of:
  - Generated native systemd units (`hostctl-net-*.service`, `hostctl-caddy.service`, `hostctl-svc-*.service`, `hostctl-db-*.service`) for both `runtime.kind = "podman"` and `runtime.kind = "docker"`.
  - `@config/Caddyfile` and `@config/generated/routes.caddy` across all routing combinations.

## 3. Tier 3 — Rootless OCI Runtime & Caddy Integration Tests (Linux CI)
- Runs in Ubuntu 24.04 CI with rootless Podman and rootless Docker matrices + `systemd --user` + `caddy:2-alpine`:
  - `caddy validate` executes against real generated `routes.caddy`.
  - Real `hostctl-ui.socket` socket-activation wakeup and idle-timeout exit verified via `ss`/`ps`.
  - Real `postgres:17-alpine` container provisioning, isolated role query check, and `pg_dump` backup/restore.

## 4. Tier 4 — 1 GB RAM VPS End-to-End Smoke Test
- Provision an Ubuntu 24.04 1 vCPU / 1 GB RAM VM via `install-vps.sh`.
- Deploy sample Turborepo workload (`app` SPA + `marketing` static + `api` Hono + `postgres`).
- Verify HTTPS/TLS routing, CI webhook deploy, rollback, Web UI SSE logs, and `RESOURCE-BUDGET.md` thresholds.
