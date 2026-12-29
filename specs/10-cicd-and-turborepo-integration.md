# SPEC-10: CI/CD & Turborepo Monorepo Integration

- **Status**: Normative
- **Constitution Refs**: `CONST-03`, `CONST-11`

---

## 1. Turborepo Build Offloading Model

Consistent with the reference Turborepo architecture (`apps/app` SPA, `apps/marketing` Astro static, `apps/server` Hono API):
- **SPEC-10.R1**: All `pnpm install`, `turbo run check/test/build`, and OCI image builds execute exclusively in **GitHub Actions** (or external CI), never on the 1 GB VPS.
- **SPEC-10.R2**: Backend Node.js monorepo services (e.g., `apps/server`) MUST package workspace dependencies cleanly (e.g. `pnpm deploy --filter=@project/server --prod /prod/server`) and set `ENV NODE_OPTIONS="--max-old-space-size=160"` and bind `0.0.0.0`.

---

## 2. Two Supported Delivery Channels

### Channel A: HTTPS Deploy API (Recommended — No SSH Key Required in CI)
1. **Static Apps (`@statics/app`, `@statics/marketing`)**:
   - CI builds static output (`pnpm turbo run build --filter=@project/app`), packs `dist/` into `app-<sha>.tar.gz`.
   - CI uploads via `curl -fsS -X POST -H "Authorization: Bearer $DEPLOY_TOKEN" -F "bundle=@app-$SHA.tar.gz" -F "release=$SHA" https://panel.example.com/api/v1/deploy/app`.
   - `hostctl` validates archive (`SPEC-09.R11`), extracts to `@statics/app/releases/<ts>-<shortSha>`, atomically flips `current` symlink, and prunes old releases.
2. **Web Services (`@web-services/api`)**:
   - CI builds `Dockerfile.api`, pushes `ghcr.io/<owner>/project-api:<git_sha>` (and optionally `:production`).
   - CI triggers `curl -fsS -X POST -H "Authorization: Bearer $DEPLOY_TOKEN" -H "Content-Type: application/json" -d '{"tag":"'"$SHA"'"}' https://panel.example.com/api/v1/deploy/api`.
   - `hostctl` updates image tag in manifest/systemd unit, pulls, restarts via `systemctl --user`, health-checks, and auto-rolls back if unhealthy.

### Channel B: SSH + `hostctl` CLI (Zero Public Control Plane Required)
1. **Static Apps**: `scp app-$SHA.tar.gz deploy@vps:/tmp/` + `ssh deploy@vps "hostctl deploy app --from /tmp/app-$SHA.tar.gz --release $SHA && rm -f /tmp/app-$SHA.tar.gz"`.
2. **Web Services**: `ssh deploy@vps "hostctl deploy api --tag $SHA"`.

---

## 3. Atomic Static Release Layout & Rollback

```text
@statics/app/
├── app.json
├── current -> releases/20261210-153000-8f3a1c2
└── releases/
    ├── 20261210-140000-4d1e9a0/
    │   ├── index.html
    │   └── assets/
    └── 20261210-153000-8f3a1c2/
        ├── index.html
        └── assets/
```

- **SPEC-10.R3**: `hostctl rollback app` swaps `current` symlink atomically to the previous directory in `releases/` without requiring Caddy restart or network traffic.
