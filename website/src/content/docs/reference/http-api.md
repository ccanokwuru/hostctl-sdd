---
title: HTTP API
description: HTTP routes, authentication, CSRF rules, request formats, and error responses for the hostctl Web UI and JSON API.
---

The Web UI and HTTP API are served by the same Axum router inside the single `hostctl` binary. The
API is reachable at the host's UI listen address (default `127.0.0.1:9090`), or via the public
panel domain after `hostctl ui enable-public` and a Caddy reload.

All API paths are under `/api/v1/`. Request and response bodies are JSON unless noted otherwise.

## Authentication

Two credentials are accepted:

1. **Browser session cookie** — `hostctl_session`, obtained from `POST /login` (or `/setup` for the
   first user). State-changing session requests must also pass CSRF validation (see below).
2. **Bearer deploy token** — `Authorization: Bearer hctl_<id>_<secret>`, created with
   `hostctl ui token create` or the Settings page. Tokens are hashed (SHA-256) at rest and carry
   scopes:
   - `["*"]` — wildcard admin token: allowed to deploy any app and to call `GET /api/v1/status`.
   - `["app", "api", "app:<name>", ...]` — deploy-only token. `GET /api/v1/status` rejects it with
     `403` `admin token required`. `POST /api/v1/deploy/<app>` requires the `api` scope and, when
     `app:<name>` scopes exist, a matching app name.

Bearer requests are exempt from CSRF checks. Session-authenticated non-GET requests require
`X-CSRF-Token` (or `_csrf` in supported bodies).

## CSRF

For protected routes (`/api/v1/sync` and all UI routes except GET/HEAD/OPTIONS):

- `X-CSRF-Token` header is checked first.
- For `application/x-www-form-urlencoded` bodies (max 512 KiB), an `_csrf` field is accepted.
- For `multipart/form-data`, the handler checks `X-CSRF-Token` or a `_csrf` form field.
- Failures return `403` JSON `{"error":"csrf validation failed"}` on `/api/*`, or `403` plain text
  `CSRF validation failed` on UI routes.
- The CSRF token is the per-session value embedded in hidden `_csrf` inputs on every HTML form.

If the session cookie is also missing, `/api/*` requests get `401` JSON
`{"error":"unauthorized"}`. HTML GET navigation redirects `303` to `/login?next=<path>` (`/login`
for `/`).

## Public API endpoints

| Method | Path | Auth | Description |
| :--- | :--- | :--- | :--- |
| `GET` | `/api/v1/health` | None | Liveness probe: `{"status":"ok"}` |
| `GET` | `/api/v1/status` | Session or wildcard bearer token | Host metrics, health cards, registry summaries |
| `POST` | `/api/v1/deploy/:name` | Bearer token (or session + CSRF) | Deploy a static app archive or trigger a service image deploy |
| `GET` | `/api/v1/status` | non-admin bearer token | `403` `{"error":"admin token required"}` |

Unknown or invalid bearer tokens return `401` `{"error":"invalid token"}` for deploy and
`{"error":"unauthorized"}` for status depending on path. A malformed `Authorization` header
returns `401` `{"error":"invalid authorization header"}` on deploy.

### `GET /api/v1/status`

Returns:

```json
{
  "metrics": {
    "ram_used_mb": 320,
    "ram_total_mb": 1024,
    "ram_pct": 31,
    "swap_used_mb": 0,
    "swap_total_mb": 1024,
    "swap_pct": 0,
    "cpu_pct": 4,
    "disk_used_gb": "6.2",
    "disk_total_gb": "25.0",
    "disk_pct": 25,
    "containers_running": 2,
    "containers_total": 3,
    "warning": ""
  },
  "services": [{ "name": "api", "status": "running", "detail": "api.example.com" }],
  "databases": [{ "name": "postgres", "status": "running", "detail": "… · network database" }],
  "mailServers": [{ "name": "mail", "status": "running", "detail": "mail.example.com (example.com)" }],
  "extensions": [{ "name": "uptime-kuma", "version": "1.0.0", "kind": "service-template", "enabled": true }],
  "caddy": { "name": "caddy", "status": "unknown", "detail": "public UI: disabled; listen 127.0.0.1:9090" },
  "containers": [{ "name": "api", "status": "running", "detail": "api.example.com" }],
  "networks": ["public-web", "database", "internal"],
  "databasesInventory": [
    { "app": "api", "engine": "postgres", "dbName": "api_db", "username": "api_user", "createdAt": "…" }
  ],
  "engines": [{ "engine": "postgres", "version": "17", "enabled": true, "network": "database" }]
}
```

- `metrics` field names are snake_case as shown. Health-card `status` values come from systemd
  unit state (for example `running`, `inactive`, `failed`, `unknown`, or `disabled` for disabled
  engines/mail).
- `extensions` lists discovered extension templates from discovery; `networks` lists network names.
- `databasesInventory` contains provisioned app databases; `engines` contains installed engine
  manifests without the image field.

### `POST /api/v1/deploy/:name` — static apps

If `@statics/<name>/app.json` exists (and there is no service-only manifest), the endpoint expects
`multipart/form-data`:

| Part | Required | Description |
| :--- | :---: | :--- |
| `file` or `bundle` | yes | Archive with extension `.tar.gz`, `.tgz`, `.tar`, or `.zip`; one file only; max `maxUploadMb` |
| `tag` or `release` | no | Release id suffix hint (sanitized/truncated by the deployer) |
| `_csrf` | session only | CSRF token if not sent as `X-CSRF-Token` header |

Rules and errors:

- Unknown apps return `404` `{"error":"App '<name>' not found"}`.
- Non-multipart requests return `400`
  `{"error":"Static deploy requires multipart/form-data with a .tar.gz, .tgz, .tar, or .zip archive"}`.
- Missing file returns `400` `{"error":"no archive file was uploaded"}`.
- Unsupported extension returns `400` validation error (`Unsupported archive ...`); an empty
  archive returns `400` `Uploaded archive is empty`; oversize uploads return `400`
  `Upload exceeds maximum size of <N> MB`.
- Deploy failures return `{"error": "<message>", "detail": "<escaped message>"}` with an HTTP
  status mapped from the error kind.
- Success returns `StaticDeployResult` JSON:
  `{app, release, previous, current, pruned, dryRun}` and runs a best-effort staging sync
  (`sync_root(root, false)`). Caddy is not reloaded.

### `POST /api/v1/deploy/:name` — web services

If `@web-services/<name>/app.json` exists (and no static manifest), the endpoint expects JSON:

```bash
curl -fsS -X POST
  -H "Authorization: Bearer $DEPLOY_TOKEN"
  -H "Content-Type: application/json"
  -d '{"tag":"<sha>"}'
  "$PANEL_URL/api/v1/deploy/api"
```

- `Content-Type` must be `application/json`; otherwise `400`
  `{"error":"Service deploy requires Content-Type: application/json with {\"tag\": \"<sha>\"}"}`.
- Body must be JSON `{"tag":"<value>"}` with no unknown fields, max 64 KiB. Parse failures return
  `400` `{"error":"Service deploy body must be JSON {\"tag\": \"<sha>\"}"}`; an invalid image tag
  returns the validation error response (`400`).
- Session auth requires `X-CSRF-Token`; token auth does not.
- Deploy acquires the exclusive host lock with zero wait; contention returns `409` JSON
  `{"error": "...", "detail": "..."}`.
- Success returns `ServiceDeployResult` JSON:
  `{app, release, tag, image, previous, unit, healthy, dryRun}` and runs a best-effort staging
  sync.
- Failed health/restart returns the error with the deploy-rolled-back status (`500`) and
  `{error, detail}`; rollback failure is recorded in release history and returns `500`.

### `POST /api/v1/sync`

- Session-authenticated only (not accessible with bearer tokens). Requires CSRF.
- Runs `sync_root(root, true)`: scan, conflict validation, registry write, route compilation and
  staging, then Caddy validation/swap/reload.
- Returns `SyncSummary` JSON:
  `{networks, databases, statics, services, mailServers, routesStaged, caddyReloaded, caddyError}`.
  A Caddy failure is recorded in `caddyError` rather than failing the whole request. Validation,
  lock, or other pre-Caddy errors return `{ "error": ... }` with the mapped HTTP status.

## UI routes

All routes below require a valid `hostctl_session` cookie. Mutating methods require CSRF as
described above. Forms respond with rendered HTML pages or redirects (`303`) carrying a `flash`
query message; HTMX endpoints may return HTML fragments.

| Method | Path | Handler / purpose |
| :--- | :--- | :--- |
| `GET` | `/` | Dashboard (metrics + health cards + registry summary) |
| `GET` | `/partials/metrics` | HTMX fragment refreshed every 5 seconds |
| `POST` | `/logout` | Clear session cookie |
| `GET`, `POST` | `/apps` | List apps (GET); generate and validate a static or service `app.json` manifest from the new-app form (POST) |
| `GET` | `/apps/new` | New app manifest generator form |
| `GET`, `PUT` | `/apps/:name` | App detail (GET); update manifest fields (PUT, HTMX fragment or full page) |
| `POST` | `/apps/:name/deploy` | Static multipart upload (`file`, `tag`, `_csrf`) or service deploy form (`tag`, `_csrf`) |
| `POST` | `/apps/:name/rollback` | Roll back to form field `release` (or default previous) |
| `POST` | `/apps/:name/action` | `action` = `start`, `stop`, or `restart` for web services; other values return `400` `Invalid action; expected start, stop, or restart`; static apps return `400` `Static apps have no systemd unit to control` |
| `GET`, `PUT` | `/apps/:name/env` | Masked `.env` editor (GET; `?reveal=<key>` returns `{"key":"…","value":"…"}` JSON); save updates (PUT) |
| `GET` | `/apps/:name/logs/stream` | SSE stream of `journalctl --user -u hostctl-svc-<name> -n 100 -f`; keeps the idle watchdog paused while open |
| `GET` | `/routes` | Compiled vs active routes view and validation status |
| `POST` | `/routes/validate` | Compile and run `caddy validate` against the staging file only; never swaps active routes or reloads Caddy |
| `POST` | `/routes/reload` | Compile, validate, swap, and reload Caddy routes |
| `GET`, `POST` | `/networks` | List networks (GET); create network (POST fields `name`, `driver`, `internal`, `_csrf`) |
| `DELETE` | `/networks/:name` | Remove unused network; returns HTML fragment (`404` unknown, `409` in use, `200` `Network removed`) |
| `GET` | `/databases` | Engines, provisioned app databases, backups |
| `POST` | `/databases/:engine/install` | Install and start engine (`postgres`/`mariadb`; `postgresql` alias accepted) |
| `POST` | `/databases/:engine/action` | Start/stop/restart engine unit; invalid action returns `400` `Invalid action; expected start, stop, or restart` |
| `POST` | `/databases/:engine/backup` | Run a manual backup |
| `POST` | `/databases/create` | Provision app database (`engine`, `app`, optional `write_env`) |
| `POST` | `/databases/drop` | Drop app database; typed confirmation must match app name |
| `POST` | `/databases/restore` | Restore backup; typed confirmation must match engine name; file must be inside the engine backup dir |
| `GET` | `/databases/connection/:app` | JSON connection info; masked by default, `?reveal=1` returns plaintext on explicit reveal; always `Cache-Control: no-store` |
| `GET`, `POST` | `/settings` | Settings page (GET); save host config and public exposure (POST) |
| `POST` | `/settings/setup` | Save setup-panel snippet fields |
| `POST` | `/settings/password` | Change signed-in admin password (`current_password`, `new_password`, `confirm_password`); audited without password material |
| `POST` | `/settings/tokens` | Create deploy token (`label`, `apps`); plaintext returned in page once |
| `POST` | `/settings/tokens/:id/revoke` | Revoke deploy token |
| `GET` | `/system` | Shared `doctor` prerequisite checks, initialization status, and sync controls |
| `POST` | `/system/sync` | Full reconciliation (`sync_root(root, true)`) with exclusive lock; reports counts and Caddy outcome |
| `POST` | `/system/init` | Initialize host tree/config/networks/UI units like `hostctl init`; `force=true` requires `confirm=init`; returns `409` when already initialized |
| `GET` | `/mail` | List mail server manifests and show the install/update form |
| `POST` | `/mail/install` | Install/update a UwUMail server (`name`, `hostname`, `domains`, optional `image`, `tls_mode`, `managesieve`, `trusted_proxies`, `dry_run`, and `confirm=install` for non-dry-run) |
| `GET` | `/extensions` | List discovered extension templates and apply form |
| `POST` | `/extensions/apply` | Materialize a new web service from an extension (`extension`, `name`, `domains`, optional `image`, `dry_run`) using `apply_extension` and conflict validation |

### New app manifest generation (`POST /apps`)

Form fields for `POST /apps`:

- Common: `_csrf`, `app_type` (`static` or `service`), `name`, `enabled` (`true`/`false`), `domains`
  (comma/newline separated), optional `env` (`KEY=value` lines written to a `0600` env file; never
  echoed back).
- Static fields: `root`, `index`, `www_redirect`, `spa`, `compression`, `headers` (`Name: Value`
  lines), `subpaths` (`/path=service[,stripPrefix][,websocket]` lines).
- Service fields: `image`, `internal_port`, `websocket`, `compression`, `headers`, `networks`
  (`name` or `name=alias` per line), optional `database_engine` (`postgres`/`mariadb`) and
  `database_name`, `health_path` + `health_interval_secs`/`health_timeout_secs`/
  `health_startup_timeout_secs`, `memory`, `cpus`, `publish_host_port`, `publish_bind`, `env_file`.

Validation (syntax, network/database/subpath references, and cross-manifest conflicts) runs before
any directory or file write. Success returns `303` to `/apps/<name>?flash=...`; failures keep the
submitted form state (except secrets) and return the mapped error status (`400`, `409`, etc.).

### Public auth and asset routes

| Method | Path | Description |
| :--- | :--- | :--- |
| `GET`, `POST` | `/login` | Login page and form (`username`, `password`, `next`). Sets `hostctl_session` cookie; rate-limited per IP with `429` + `Retry-After` |
| `GET`, `POST` | `/setup` | First-run admin creation only while no users exist. Uses `hostctl_setup_csrf` cookie and form `username`, `password`, `confirm`, `_csrf` |
| `GET` | `/assets/:hash/:file` | Embedded immutable assets (`htmx.min.js`, `alpine-csp.min.js`, `app.css`, `app.js`) with `Cache-Control: public, max-age=31536000, immutable`. Mismatched hash or file returns `404` |

- Login failures return `401` with the login page and `Invalid username or password.`
- Failed logins are limited to 5 per 60 seconds per client IP, followed by 60s, 120s, and 300s
  cooldowns. Setup attempts share the limiter.
- `/login?next=` only redirects to safe local paths (open redirects are rejected).
- Session cookies are `HttpOnly`, `SameSite=Lax`, and `Secure` when the request is HTTPS (direct or
  forwarded).

## Error status mapping

`HostctlError` variants map to HTTP statuses consistently in UI and API handlers:

| Error kind | HTTP status |
| :--- | :---: |
| `ValidationError`, `PathTraversal`, `ConfigError`, `SchemaValidationError`, `InvalidArgument`, `ConfirmationRequired` | `400` |
| `NotFound` | `404` |
| `AlreadyExists`, `DependencyConflict`, `LockContention` | `409` |
| `Unsupported` | `501` |
| `CaddyReloadFailed` | `502` |
| `DeployRolledBack`, `RollbackFailed`, I/O and general errors | `500` |

JSON API errors generally use `{"error":"..."}`; deploy errors include an HTML-escaped
`detail` field. UI pages render the error inline or as an `.alert.error` fragment.

## Security headers

Every response carries:

```text
Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'
X-Content-Type-Options: nosniff
X-Frame-Options: DENY
```

Assets are embedded (no CDN references), and Alpine.js is the CSP build so no `unsafe-eval` is
required. UI mutations, login events, token operations, and deploys are written to the audit log
without secret values.
