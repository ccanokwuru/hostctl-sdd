---
title: CI/CD deploys
description: Build in CI, push images or upload static archives, and deploy with scoped bearer tokens through the HTTPS API or the CLI over SSH.
---

All builds, package installs, and image builds happen in CI, never on the 1 GB VPS. The host only
accepts a static archive or pulls a prebuilt container image and deploys it into an existing app
manifest. There are two delivery channels: the HTTPS deploy API with scoped bearer tokens, and the
CLI over SSH.

## Preview status

- The deploy endpoints, token management, and CLI deploys work in the v0.1 preview.
- The repository includes two reference workflows, `.github/workflows/deploy-api-mode.yml` and
  `.github/workflows/deploy-ssh-mode.yml`, which illustrate both channels. They call the ungrouped
  `hostctl deploy ...` spelling from the specification; the current preview CLI uses
  `hostctl apps deploy ...` (see [CLI reference](/docs/reference/cli/)).
- The HTTPS API is only reachable when the Web UI is exposed (for example via
  `hostctl ui enable-public --domain panel.example.com` plus `hostctl system sync`) or through an
  SSH tunnel.
- Deploying requires the app manifest to already exist under `@statics/<name>/app.json` or
  `@web-services/<name>/app.json`.

## Deploy tokens

Create tokens on the host with the CLI or in the Web UI settings page:

```bash
hostctl ui token create github-actions --apps '*'
hostctl ui token create marketing-ci --apps marketing,api
hostctl ui token list
hostctl ui token revoke github-actions
```

- `--apps` accepts `*` (default) or a comma-separated list of app names.
- A wildcard token stores scopes `["*"]` and acts as an admin token (`GET /api/v1/status` accepts
  it, and it can deploy any app).
- A scoped token stores `["app", "api", "app:<name>", ...]`. Deploy requires the `api` scope and,
  when `app:<name>` entries exist, a matching app name. Otherwise the API returns `403`
  `token scope does not permit deploying this app`.
- The plaintext token (`hctl_<24-char id>_<secret>`) is printed once at creation and never stored.
  `@config/auth/tokens.json` keeps only id, label, scopes, SHA-256 digest, creation time, and last
  used time, with mode `0600`. The UI shows the token once after creation.
- `ui token list` prints `ID LABEL SCOPES CREATED LAST USED` or `No deploy tokens configured.`
- `ui token revoke <id>` accepts an exact id, a unique id prefix, or an exact label and prints
  `Revoked token '<label>' (<id>)`.

Keep tokens in CI secrets (`HOSTCTL_DEPLOY_TOKEN`). Rotate by creating a new token and revoking the
old one.

## Channel A: HTTPS deploy API

Both deploy endpoints accept `Authorization: Bearer <token>` or an authenticated browser session
(a session deploy must also send `X-CSRF-Token`). Authenticated token requests do not need CSRF.

### Static apps

Build the site in CI, pack the output directory into `.tar.gz`, `.tgz`, `.tar`, or `.zip`, and
POST it as multipart form data:

```bash
tar -czf "app-${GITHUB_SHA}.tar.gz" -C dist .

curl -fsS -X POST \
  -H "Authorization: Bearer ${DEPLOY_TOKEN}" \
  -F "bundle=@app-${GITHUB_SHA}.tar.gz" \
  -F "release=${GITHUB_SHA}" \
  "${PANEL_URL}/api/v1/deploy/app"
```

- The archive field may be named `bundle` or `file`.
- The optional release hint field may be named `tag` or `release` (here `${GITHUB_SHA}` becomes the
  release id suffix and is sanitized/truncated as needed).
- The archive format is detected from its extension; the upload is limited by
  `maxUploadMb` in `@config/host.json` (default 50 MB). Non-file form fields are capped at 8 KiB.
- Requests must be `multipart/form-data`; otherwise the API returns `400`
  `Static deploy requires multipart/form-data with a .tar.gz, .tgz, .tar, or .zip archive`.
  A missing file returns `400` `no archive file was uploaded`.
- The server validates the archive against Zip/Tar Slip, symlinks, and size limits, extracts it to
  `@statics/<app>/releases/<YYYYMMDD-HHMMSS>-<tag>`, atomically flips `current`, and prunes old
  releases beyond `staticRetention` (default 5).
- On success the response is the `StaticDeployResult` JSON
  (`app`, `release`, `previous`, `current`, `pruned`, `dryRun`), and a best-effort registry/route
  staging sync runs (`sync_root(root, false)`). Caddy is not reloaded.

See [Static sites](/docs/guides/static-sites/) for the full release layout and rollback rules.

### Web services

Build and push the container image in CI, then trigger a deploy with a JSON body. `Dockerfile.api`
is builder-agnostic (Docker, Podman, Buildah, nerdctl); the root `Dockerfile` builds `hostctl`
itself, not an app payload.

```bash
docker build -f Dockerfile.api -t "ghcr.io/acme/project-api:${GITHUB_SHA}" .
docker push "ghcr.io/acme/project-api:${GITHUB_SHA}"

curl -fsS -X POST \
  -H "Authorization: Bearer ${DEPLOY_TOKEN}" \
  -H "Content-Type: application/json" \
  -d "{\"tag\":\"${GITHUB_SHA}\"}" \
  "${PANEL_URL}/api/v1/deploy/api"
```

- `Content-Type` must be `application/json`; otherwise the API returns `400`
  `Service deploy requires Content-Type: application/json with {"tag": "<sha>"}`.
- The body must be exactly `{"tag":"<value>"}` with no unknown fields and is capped at 64 KiB.
  Missing, malformed, or unknown fields return `400`
  `Service deploy body must be JSON {"tag": "<sha>"}`; the tag is validated as an image tag.
- hostctl resolves the tag against the manifest image, pulls it with the configured runtime first,
  atomically updates the manifest, renders/installs `hostctl-svc-<name>.service`, runs
  `daemon-reload` and restarts the unit, then polls the container health endpoint.
- If the service is unhealthy after the restart, hostctl restores the previous manifest bytes and
  unit, restarts, and re-checks. The deploy response carries the error with the deploy failure
  status; the release history records `rolled_back` or `rollback_failed`.
- On success hostctl appends a `healthy` release entry to `releases.json` (capped by
  `releaseRetention`, default 5) and refreshes the registry. Caddy is not reloaded.

See [Web services](/docs/guides/web-services/) for health check and rollback details.

### API errors

- Unknown app: `404` `{"error":"App '<name>' not found"}`.
- Invalid or missing token: `401` `{"error":"invalid token"}` or
  `{"error":"unauthorized"}`; a malformed `Authorization` header returns `401`
  `{"error":"invalid authorization header"}`.
- Scope mismatch: `403` `{"error":"token scope does not permit deploying this app"}`.
- Validation, conflict, deploy, lock, and Caddy errors use the standard exit-code-aligned HTTP
  statuses; deploy failures return `{"error": ..., "detail": ...}`.

The API is described in full in [HTTP API](/docs/reference/http-api/).

## Channel B: SSH and CLI

With no public panel, CI copies artifacts over SSH and runs grouped CLI commands on the host:

```bash
scp "app-${GITHUB_SHA}.tar.gz" deploy@vps:/tmp/
ssh deploy@vps \
  "hostctl apps deploy app --from /tmp/app-${GITHUB_SHA}.tar.gz --tag ${GITHUB_SHA} && rm -f /tmp/app-${GITHUB_SHA}.tar.gz"

ssh deploy@vps "hostctl apps deploy api --tag ${GITHUB_SHA}"
```

- Static apps require `--from <directory|archive>`; without it the CLI errors with
  `Static app '<name>' requires --from <directory|archive>`.
- `--tag` is aliased as `--release`. For services it selects the image tag (defaults to the current
  manifest image); for static apps it seeds the release id suffix.
- `--dry-run` validates/pulls nothing and mutates nothing where supported: static deploy validates
  with a temporary staging directory, service deploy skips the pull and manifest/unit mutations.
- `--force` is accepted for parity; static deploy treats it as a no-op, and service deploy still
  auto-rolls back on failed health/restart checks because health verification is never bypassed.

## Rollback in CI

If a release needs reverting:

```bash
hostctl apps rollback marketing
hostctl apps rollback api --to <previous-tag-or-release-id>
```

- Static rollback flips `current` to the previous release (or the `--to <release>` id) without a
  Caddy reload.
- Service rollback deploys a previously recorded healthy tag or image tag through the same
  pull/restart/health pipeline. `--to` also accepts `--target`.

## Recommended build notes

- For Node.js monorepos, package workspace dependencies into a self-contained production folder in
  CI (for example `pnpm deploy --filter=@project/server --prod`), bind the server to `0.0.0.0`,
  and set a bounded heap such as `NODE_OPTIONS="--max-old-space-size=160"` so the container fits a
  1 GB host.
- Static builds should emit plain files; hostctl never executes scripts or binaries found in
  static releases or service directories.
- Keep one hostctl root writable by the deploy user so CI-initiated API deploys and SSH CLI deploys
  serialize on the same `@runtime/locks/hostctl.lock`.
- `systemctl --user` must be available for service deploys; see
  [Installation](/docs/getting-started/installation/).
