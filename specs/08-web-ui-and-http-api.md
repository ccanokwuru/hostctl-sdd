# SPEC-08: Socket-Activated Web UI & HTTP API

- **Status**: Normative
- **ADRs**: `ADR-002`, `ADR-003`
- **Constitution Refs**: `CONST-02`, `CONST-04`, `CONST-11`, `CONST-14`

---

## 1. Socket Activation & Idle Watchdog

- **SPEC-08.R1**: `hostctl ui serve` MUST check `SD_LISTEN_FDS` (`listenfd` crate). If FD `3` is provided by `systemd --user` (`hostctl-ui.socket`), bind `axum::serve` directly to that TCP listener; otherwise bind to `host.ui.listen` (default `127.0.0.1:9090`).
- **SPEC-08.R2 — Idle Watchdog**:
  - Track `last_activity` timestamp + `active_sse_streams` atomic counter + `active_mutations` counter.
  - When `idle_timeout > 0` (default `600s`), a background tokio task polls every `15s`. When `now - last_activity >= idle_timeout` AND `active_sse_streams == 0` AND `active_mutations == 0`, trigger graceful Axum shutdown and exit `0`.
  - When `idle_timeout == 0` (e.g., manual foreground dev run), disable auto-shutdown.

---

## 2. Embedded Frontend Stack (`ADR-003`)

- **SPEC-08.R3**: Compile HTML templates with `askama` (type-checked at compile time).
- **SPEC-08.R4**: Bundle `htmx.min.js`, `alpine.min.js`, and `app.css` inside the binary (`include_bytes!`) served under immutable hashed asset routes `/assets/<hash>/...` with `Cache-Control: public, max-age=31536000, immutable`. No external CDN requests (works offline / behind strict CSP).

---

## 3. Web UI Routes (SSR + HTMX Partials)

All routes except `/login` and `/assets/*` and `/api/v1/health` require an authenticated session (`SPEC-09`).

| Method & Path | Purpose | HTMX / Behavior |
| :--- | :--- | :--- |
| `GET /login` / `POST /login` | Admin login page | Argon2id verify + session cookie + CSRF token |
| `GET /setup` / `POST /setup` | First-run admin setup page (public only while no admin user exists) | Creates the initial Argon2id admin account, starts a session, and redirects `/`; returns `303 /login` once any user exists |
| `POST /logout` | Destroy session | Clears cookie, redirects `/login` |
| `GET /` | **Dashboard** | VPS RAM/swap/CPU/disk gauges + Caddy/DB/service health cards + quick actions; HTMX auto-refresh partial `GET /partials/metrics` every `5s` |
| `GET /apps` | **Apps & Statics** | Unified view of `@statics` and `@web-services` |
| `GET /apps/new` / `POST /apps` | Create static app or web service | Generates validated `app.json` + optional `deployment.env` + runs `sync` |
| `GET /apps/:name` | **App Detail** | Manifest editor (structured fields), release history + Rollback button, Deploy trigger (tag input or `.tar.gz`/`.zip` upload), masked `.env` editor, live logs tab |
| `PUT /apps/:name` | Update manifest | Validates + atomic write + `sync` |
| `POST /apps/:name/deploy` | Trigger deploy | Supports `tag` (service) or multipart archive upload (static) |
| `POST /apps/:name/rollback` | Rollback release | Restores selected/previous release |
| `POST /apps/:name/action` | `start\|stop\|restart` | Controls systemd unit |
| `GET /apps/:name/env` / `PUT /apps/:name/env` | Masked `.env` editor | Values masked by default (`••••`); reveal requires explicit click; writes atomically mode `0600` |
| `GET /apps/:name/logs/stream` | **SSE Live Logs** | `text/event-stream` tailing `journalctl --user -u hostctl-svc-<name>` (`flush_interval -1`) |
| `GET /routes` | **Caddy Routes** | Displays compiled `routes.caddy`, validation status, and `Validate & Reload` button (`POST /routes/reload`) |
| `GET /networks` | **Networks** | List networks + members; create (`POST /networks`) / remove (`DELETE /networks/:name`) |
| `GET /databases` | **Databases** | Postgres/MariaDB status, Install/Start/Stop, Create App DB modal, Backup Now (`POST /databases/:engine/backup`), Backup list, guarded Restore/Drop modal (requires typing resource name) |
| `GET /settings` | **Settings & Tokens** | `host.json` settings (ACME email, retention, public UI CIDR allowlist), deployment/CI setup variables (`HOSTCTL_PANEL_URL`, `HOSTCTL_DEPLOY_TOKEN`, `HOSTCTL_SSH_HOST`, `HOSTCTL_SSH_USER`, `HOSTCTL_SSH_KEY`, `EMAIL`, `HOSTCTL_USER`, `HOSTCTL_ROOT`, `HOSTCTL_RUNTIME`, `VERSION`, `RUST_LOG`) with secrets masked, CI/CD Deploy Tokens CRUD |
| `POST /settings/setup` | Save deployment/CI setup section of `host.json` | Validates and atomically writes `@config/host.json`; blank secret fields keep existing values; secrets are never echoed back into HTML |

---

## 4. Machine API (`JSON` Endpoints under `/api/v1`)

| Method & Path | Auth | Purpose |
| :--- | :--- | :--- |
| `GET /api/v1/health` | Public (minimal `{ "status": "ok" }`) | Liveness probe |
| `GET /api/v1/status` | Session or Admin Token | JSON status of host metrics, containers, networks, DBs |
| `POST /api/v1/deploy/:name` | Scoped **Deploy Token** (`Bearer`) or Session | Trigger CI/CD deploy (`{"tag": "<sha>"}` for services, or `multipart/form-data` `.tar.gz`/`.zip` for statics); acquires `flock` (returns `409` if locked, `200` with release summary on success, `500` with rollback detail on failure). |
| `POST /api/v1/sync` | Session | Trigger full `hostctl sync` |
