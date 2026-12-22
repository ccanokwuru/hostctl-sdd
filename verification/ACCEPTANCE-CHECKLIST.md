# Acceptance Checklist & Traceability Matrix (`ACCEPTANCE-CHECKLIST.md`)

Maps every Constitutional invariant and Specification to its Phase and Verification Gate.

| Rule / Spec | Requirement Summary | Phase | Verification Gate |
| :--- | :--- | :---: | :--- |
| `CONST-01`, `RESOURCE-BUDGET` | Fits 1 vCPU / 1 GB RAM / 25 GB SSD with 1–2 GB swap | Phase 0, 6 | Tier 4 VM `free -m` & `<runtime> stats` |
| `CONST-02`, `ADR-002`, `SPEC-08.R1..R2` | Socket-activated Web UI, 0 MB idle, < 15 MB active | Phase 5 | Tier 3 socket test + RSS check |
| `CONST-03`, `SPEC-10` | Zero Node/pnpm on VPS; Turborepo + `pnpm deploy` in CI | Phase 0, 6 | `install-vps.sh` + GH Actions workflow |
| `CONST-04`, `ADR-003`, `SPEC-08.R3..R4` | Single Rust binary with embedded SSR + HTMX + Alpine CSP | Phase 5, 6 | `cargo build --release` single artifact |
| `CONST-05`, `SPEC-01`, `SPEC-02` | Manifests authoritative; derived `registry.json`; conflict checks | Phase 1 | Tier 1 schema & conflict unit tests |
| `CONST-06`, `ADR-004`, `ADR-007`, `SPEC-03` | Runtime-agnostic systemd units + `systemctl --user` own containers (Podman or Docker); minimal restart diff | Phase 2 | Tier 2 golden files (Podman + Docker) + Tier 3 runtime test |
| `CONST-07`, `SPEC-03.R5..R6` | Reconciliation + health checks + auto-rollback | Phase 2, 3 | Tier 1 rollback exit-code `5` test |
| `CONST-08`, `ADR-005`, `SPEC-04` | Structured Caddy DSL only; `caddy validate` + atomic swap + reload | Phase 3 | Tier 2 golden files + Tier 3 `caddy validate` |
| `CONST-09`, `CONST-10` | Never exec app scripts; arg-array process calls only | Phase 1–6 | Code review + unit tests |
| `CONST-11`, `SPEC-02.R1..R3` | `flock` locking + atomic temp-file writes | Phase 0, 1 | Tier 1 lock contention test (exit `4` / `409`) |
| `CONST-12`, `SPEC-05`, `SPEC-06` | Private services & internal-only global DBs (`postgres`/`mariadb`) | Phase 2, 4 | Tier 1 validation + Tier 3 network isolation |
| `CONST-13`, `SPEC-06.R11` | Destructive DB gates (`--yes --confirm`) + safety snapshots | Phase 4, 5 | Tier 1 exit `8` test + UI modal test |
| `CONST-14`, `SPEC-09` | Localhost-default UI, Argon2id, HTTP-only cookies, CSRF, CIDR, Zip Slip | Phase 5, 6 | Tier 1 & Tier 3 auth/security integration tests |
