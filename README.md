# `hostctl` Spec-Driven Development (SDD) Kit

Welcome to the Spec-Driven Development (SDD) Kit for **`hostctl`** — a lightweight, standalone Rust VPS management tool (CLI + socket-activated Web UI) designed for resource-constrained Linux servers (**1 vCPU · 1 GB RAM · 25 GB SSD**) running **Caddy**, **a rootless OCI runtime (Podman default or Docker) + systemd user units**, **named networks**, **optional shared PostgreSQL/MariaDB**, and **Turborepo CI/CD artifact deployments**.

> **Status**: Specifications, JSON Schemas, ADRs, Phased Roadmap, and Verification Matrix complete. Ready for Phase 0 implementation.

---

## 1. How to Use This SDD Kit

1. **Read the non-negotiables first**: [`00-CONSTITUTION.md`](./00-CONSTITUTION.md), [`01-ARCHITECTURE.md`](./01-ARCHITECTURE.md), and [`02-GLOSSARY.md`](./02-GLOSSARY.md).
2. **Understand key design trade-offs**: Read [`adr/`](./adr/) (`ADR-001` through `ADR-007`).
3. **Implement strictly in phase order**: Work through [`phases/PHASE-0-foundation-and-bootstrap.md`](./phases/PHASE-0-foundation-and-bootstrap.md) through [`phases/PHASE-6-cicd-hardening-and-release.md`](./phases/PHASE-6-cicd-hardening-and-release.md).
4. **Never invent manifest fields or Caddy directives**: All contracts are normatively defined in [`specs/`](./specs/) and [`schemas/`](./schemas/).
5. **Verify every phase before advancing**: Use [`verification/TEST-STRATEGY.md`](./verification/TEST-STRATEGY.md), [`verification/RESOURCE-BUDGET.md`](./verification/RESOURCE-BUDGET.md), and [`verification/ACCEPTANCE-CHECKLIST.md`](./verification/ACCEPTANCE-CHECKLIST.md).

---

## 2. Repository Map

| Directory / File | Purpose |
| :--- | :--- |
| [`AGENTS.md`](./AGENTS.md) | Universal AI coding agent operating manual and phase workflow |
| [`CLAUDE.md`](./CLAUDE.md) | Claude Code session rules and spec-first guardrails |
| [`00-CONSTITUTION.md`](./00-CONSTITUTION.md) | Immutable architectural invariants, safety rules, and 1 GB RAM principles |
| [`01-ARCHITECTURE.md`](./01-ARCHITECTURE.md) | System context, component boundaries, memory budget, and `/opt/host/` layout |
| [`02-GLOSSARY.md`](./02-GLOSSARY.md) | Canonical domain terminology used across all specs and schemas |
| [`adr/`](./adr/) | Seven Architecture Decision Records explaining *why* choices were made |
| [`specs/`](./specs/) | Eleven normative specifications (`SPEC-01` .. `SPEC-11`) |
| [`schemas/`](./schemas/) | Seven JSON Schema (Draft 2020-12) machine-checkable contracts |
| [`phases/`](./phases/) | Seven ordered delivery phases (`PHASE-0` .. `PHASE-6`) with task checklists |
| [`verification/`](./verification/) | Test strategy, resource budget enforcement, and traceability matrix |

---

## 3. Specification Index

| ID | Spec File | Covers |
| :--- | :--- | :--- |
| `SPEC-01` | [`specs/01-filesystem-and-manifests.md`](./specs/01-filesystem-and-manifests.md) | `/opt/host/` tree, `host.json`, `@statics`, `@web-services`, `@infrastructure`, `@networks` |
| `SPEC-02` | [`specs/02-discovery-and-registry.md`](./specs/02-discovery-and-registry.md) | Scanner algorithm, conflict rules, `flock` locking, derived `registry.json` |
| `SPEC-03` | [`specs/03-reconciliation-and-units.md`](./specs/03-reconciliation-and-units.md) | Desired vs actual state diff, runtime-agnostic systemd unit generation, health checks, rollback |
| `SPEC-04` | [`specs/04-caddy-routing-and-tls.md`](./specs/04-caddy-routing-and-tls.md) | Safe routing DSL, `routes.caddy` compiler, `caddy validate` + atomic reload |
| `SPEC-05` | [`specs/05-networking-and-ports.md`](./specs/05-networking-and-ports.md) | Named OCI networks (Podman/Docker), DNS aliases, internal isolation, optional host ports `31000–31999` |
| `SPEC-06` | [`specs/06-databases-and-backups.md`](./specs/06-databases-and-backups.md) | Optional PostgreSQL 17 & MariaDB 11.4, per-app roles/DBs, dump/restore, retention |
| `SPEC-07` | [`specs/07-cli-interface.md`](./specs/07-cli-interface.md) | `clap` CLI grammar, flags, exit codes, JSON output, confirmation prompts |
| `SPEC-08` | [`specs/08-web-ui-and-http-api.md`](./specs/08-web-ui-and-http-api.md) | Socket-activated Axum server, HTMX + Alpine SSR console, SSE logs, API v1 |
| `SPEC-09` | [`specs/09-security-auth-and-secrets.md`](./specs/09-security-auth-and-secrets.md) | Argon2id auth, HTTP-only cookies, CSRF, CIDR allowlist, CI tokens, `.env` masking |
| `SPEC-10` | [`specs/10-cicd-and-turborepo-integration.md`](./specs/10-cicd-and-turborepo-integration.md) | Turborepo + `pnpm deploy` + GitHub Actions, SHA tags, static tarballs, webhook & SSH |
| `SPEC-11` | [`specs/11-vps-bootstrap-and-operations.md`](./specs/11-vps-bootstrap-and-operations.md) | Ubuntu 24.04 bootstrap, rootless Podman or Docker, sysctl port 80, 1–2 GB swap, UFW, pruning |

---

## 4. Recommended Coding Agent Prompt Pattern

When executing a phase with an AI coding agent:

> "Read `00-CONSTITUTION.md`, `01-ARCHITECTURE.md`, and `phases/PHASE-X-*.md` along with its referenced `specs/*.md` and `schemas/*.schema.json`. Implement only the deliverables in Phase X, write all tests listed in the phase's Verification Gate, and confirm every acceptance criterion passes before stopping."
