# CLAUDE.md

Guidance for **Claude Code** when working in this repository (`hostctl` SDD Kit and subsequent Rust implementation).

@AGENTS.md

---

## Claude Code Session Rules

1. **Always Ground Work in the SDD Kit**:
   - Read [00-CONSTITUTION.md](./00-CONSTITUTION.md) and [01-ARCHITECTURE.md](./01-ARCHITECTURE.md) at the start of any implementation session.
   - Load the active [phases/PHASE-X-*.md](./phases/), its referenced [specs/*.md](./specs/), and [schemas/*.schema.json](./schemas/) before editing code.
2. **Respect Spec Boundaries**:
   - Do **not** modify `00-CONSTITUTION.md`, `adr/*.md`, or `schemas/*.schema.json` silently while implementing a phase—flag any needed contract change explicitly first.
   - Keep `hostctl` independent of any Turborepo application repository (`CONST-03`).
3. **Architecture Guardrails (Quick Check)**:
   - Backend + CLI + Web UI live in a single Rust crate (`clap` + `tokio` + `serde` + `axum` + `askama` + `argon2`).
   - Web UI uses server-rendered HTML + embedded HTMX + `@alpinejs/csp` (no `'unsafe-eval'`, no Node/npm toolchain).
   - Web UI runs via `systemd --user` socket activation (`hostctl-ui.socket`) with idle shutdown (`SPEC-08.R2`).
   - All subprocess calls (configured OCI runtime `podman`/`docker`, `systemctl`, `caddy`, `pg_dump`, `mariadb-dump`) use argument arrays, never shell strings.
   - All state mutations hold advisory `flock` on `@runtime/locks/hostctl.lock` and perform atomic temp-file writes.
4. **Before Finishing Any Task**:
   - Run the phase's Verification Gate tests (`cargo test --lib`, `cargo test --test snapshots`, and Linux OCI runtime integration tests where applicable).
   - Cross-check your changes against [verification/ACCEPTANCE-CHECKLIST.md](./verification/ACCEPTANCE-CHECKLIST.md) and [verification/RESOURCE-BUDGET.md](./verification/RESOURCE-BUDGET.md).
   - Never claim tests or runtime checks passed unless actually executed and observed after your final edit.
