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
| `GET /apps/new` / `POST /apps` | Create static app or web service manifest | Structured form covering schema fields (`domains`, `wwwRedirect`, `root`, `index`, `spa`, `compression`, `headers`, `subpaths` for statics; `image`, `internalPort`, `websocket`, `compression`, `headers`, `networks`, optional `database`, `health`, `resources`, `publishHostPort`, `publishBind`, `envFile` for services) + optional `deployment.env` (`0600`). Validates syntax, references, and cross-manifest conflicts before any atomic write, then runs `sync` |
| `GET /apps/:name` | **App Detail** | Manifest editor (structured fields), release history + Rollback button, Deploy trigger (tag input or `.tar.gz`/`.zip` upload), masked `.env` editor, live logs tab |
| `PUT /apps/:name` | Update manifest | Validates + atomic write + `sync` |
| `POST /apps/:name/deploy` | Trigger deploy | Supports `tag` (service) or multipart archive upload (static) |
| `POST /apps/:name/rollback` | Rollback release | Restores selected/previous release |
| `POST /apps/:name/action` | `start\|stop\|restart` | Controls systemd unit |
| `GET /apps/:name/env` / `PUT /apps/:name/env` | Masked `.env` editor | Values masked by default (`••••`); reveal requires explicit click; writes atomically mode `0600` |
| `GET /apps/:name/logs/stream` | **SSE Live Logs** | `text/event-stream` tailing `journalctl --user -u hostctl-svc-<name>` (`flush_interval -1`) |
| `GET /routes` | **Caddy Routes** | Displays compiled `routes.caddy`, validation status, `Validate only` (`POST /routes/validate`), and `Validate & Reload` (`POST /routes/reload`) |
| `POST /routes/validate` | Validate compiled routes without swapping active routes | Exclusively locked; compiles manifests, writes only the staging file, runs `caddy validate`, never reloads. Flash/error reports result |
| `GET /networks` | **Networks** | List networks + members; create (`POST /networks`) / remove (`DELETE /networks/:name`) |
| `GET /databases` | **Databases** | Postgres/MariaDB status, Install/Start/Stop/Restart, Create App DB modal (optional explicit DB name), Backup Now (`POST /databases/:engine/backup`), Backup list, masked connection info with explicit reveal, guarded Restore/Drop modal (requires typing resource name) |
| `GET /databases/connection/:app` | JSON connection info for a provisioned app database | Masked (`********`) by default. `?reveal=1` returns plaintext only on explicit reveal; must not be cached (`Cache-Control: no-store`) |
| `GET /system` | **System** | Shows shared VPS prerequisite `doctor` checks (name, pass/fail, details), initialization controls, and health/reconciliation actions |
| `POST /system/sync` | Run full reconciliation (`sync_root` with Caddy reload) | Exclusively locked; reports networks/databases/statics/services/mail counts and Caddy outcome in flash/errors |
| `POST /system/init` | Initialize directory tree, default networks, base Caddyfile, host config, and UI units | Reuses the same initialization routine as `hostctl init`; returns `409` when already initialized without `force`. `force=true` requires typed confirmation `init` and is audited |
| `GET /mail` | **Mail Servers** | Lists mail server manifests (`@infrastructure/mail/*/app.json`) and provides install/update form |
| `POST /mail/install` | Install or update a UwUMail mail server | Reuses `mail install` manifest building, cross-manifest conflict checks, and install orchestration. Supports `dry_run=true` (no disk/runtime mutations). Requires typed confirmation `install` when enabling a non-dry-run install that pulls/starts a unit; never echoes secrets |
| `GET /extensions` | **Extensions** | Lists discovered `@extensions/*/extension.json` templates and provides apply form |
| `POST /extensions/apply` | Materialize a new web service from an extension | Reuses `ext apply`; cross-manifest validation precedes writes; supports `dry_run=true`; non-dry-run syncs registry/staging after success |
| `GET /settings` | **Settings, Tokens & Admin** | `host.json` settings (ACME email, retention, public UI CIDR allowlist), deployment/CI setup variables (`HOSTCTL_PANEL_URL`, `HOSTCTL_DEPLOY_TOKEN`, `HOSTCTL_SSH_HOST`, `HOSTCTL_SSH_USER`, `HOSTCTL_SSH_KEY`, `EMAIL`, `HOSTCTL_USER`, `HOSTCTL_ROOT`, `HOSTCTL_RUNTIME`, `VERSION`, `RUST_LOG`) with secrets masked, CI/CD Deploy Tokens CRUD, and admin password change form |
| `POST /settings/setup` | Save deployment/CI setup section of `host.json` | Validates and atomically writes `@config/host.json`; blank secret fields keep existing values; secrets are never echoed back into HTML |
| `POST /settings/password` | Change the signed-in admin account password | Requires current password verification + new password confirmation + `SPEC-09` password length rules; Argon2id hash written atomically (`0600`) under exclusive lock; audited without password material |

### 3.1 CLI Parity Scope

The Web UI provides real implementations for CLI domains that have implemented domain behavior; it MUST NOT fake unimplemented CLI commands.

- Real Web UI coverage: apps list/detail/create/update/deploy/rollback/service actions/env/logs, routes show/validate/reload, networks list/create/remove (real host manifest operations even though `hostctl networks *` CLI commands remain preview stubs), database engine install/start/stop/restart/backup, app DB create/drop/restore, connection info (masked by default), system doctor/init/sync, mail list/install, extensions list/apply, settings/setup/tokens, admin password change.
- Preview/unsupported CLI commands that MUST NOT be presented as working Web UI actions: `hostctl apps remove|status|start|stop|restart|logs`, `hostctl networks *`, `hostctl ports *`, `hostctl infra *`, and YAML output modes. The Web UI may show read-only notes for these limitations but MUST NOT expose fake mutating endpoints.
- All new mutation handlers MUST use `state.begin_mutation()`, an exclusive `flock` (`try_lock`), atomic writes, CSRF validation, and `audit_ui`. Destructive/force flows require typed confirmation (`force init` → `init`; mail install → `install`; DB drop/restore → resource name).

---

## 4. Machine API (`JSON` Endpoints under `/api/v1`)

| Method & Path | Auth | Purpose |
| :--- | :--- | :--- |
| `GET /api/v1/health` | Public (minimal `{ "status": "ok" }`) | Liveness probe |
| `GET /api/v1/status` | Session or Admin Token | JSON status of host metrics, containers, networks, DBs |
| `POST /api/v1/deploy/:name` | Scoped **Deploy Token** (`Bearer`) or Session | Trigger CI/CD deploy (`{"tag": "<sha>"}` for services, or `multipart/form-data` `.tar.gz`/`.zip` for statics); acquires `flock` (returns `409` if locked, `200` with release summary on success, `500` with rollback detail on failure). |
| `POST /api/v1/sync` | Session | Trigger full `hostctl sync` (exclusive `flock`; `409` when locked) |
