# Phase 6: Scoped CI/CD Deploy API, Turborepo Integration & Release

- **Specs**: `SPEC-08` (`/api/v1/deploy/*`), `SPEC-09.R8..R14`, `SPEC-10`, `SPEC-11`
- **Entry Criteria**: Phase 5 Verification Gate passed.

## Tasks
- [ ] Implement scoped CI/CD deploy tokens (`hostctl ui token create|list|revoke`, SHA-256 storage, `subtle` constant-time verify, per-app scope check).
- [ ] Implement `POST /api/v1/deploy/:name` supporting both JSON OCI `{ "tag": "<sha>" }` and multipart static `.tar.gz`/`.zip` upload (with `maxUploadMb` and Zip/Tar Slip guards).
- [ ] Implement audit logger (`@runtime/audit.log` JSONL, secret-free).
- [ ] Author reference Turborepo GitHub Actions workflow templates (`deploy-api-mode.yml` and `deploy-ssh-mode.yml`) + `Dockerfile.api` (`pnpm deploy`) + `scripts/install-vps.sh`.
- [ ] Run full end-to-end verification on a 1 vCPU / 1 GB RAM Ubuntu 24.04 VM (deploying `app` static + `marketing` static + `server` Hono + `postgres`).
- [ ] Build release binary (`cargo build --release`, stripped) and verify binary size & resource budget (`verification/RESOURCE-BUDGET.md`).

## Verification Gate
- API tests verify token scoping (`403` for out-of-scope app), `409` on lock contention, multipart static deploy + rollback, and audit log emission without secrets.
- Full 1 GB RAM VM smoke test passes all items in `verification/ACCEPTANCE-CHECKLIST.md`.
