---
title: Web UI
description: Operate hostctl from the socket-activated Axum Web UI, configure access and security, and understand its preview limits.
---

The Web UI is an Axum server embedded in the single `hostctl` binary. It renders Askama SSR pages
with embedded HTMX and `@alpinejs/csp`, serves SSE log streams, and exposes the JSON API. It is
designed to stay off when unused: in production it starts via `hostctl-ui.socket` and shuts itself
down after an idle timeout.

## Preview status

- `system init` installs only `hostctl-ui.socket` and `hostctl-ui.service` (on non-Unix systems,
  unit installation is skipped unless `HOSTCTL_SYSTEMD_USER_DIR` is set). It does **not** enable
  linger for you; run `loginctl enable-linger <user>` yourself and verify with `hostctl system doctor`.
- In the preview the UI is served from `ui serve` over the configured listen address (default
  `127.0.0.1:9090`) or from the socket-activated file descriptor. There is no always-on daemon.
- Public exposure through Caddy is configured with `ui enable-public`, but that command only stages
  routes and registry state; it does not reload Caddy. Run `hostctl system sync` to apply routes.
- The CLI's `--dry-run` flag is ignored by `ui password`, `ui enable-public`, `ui disable-public`,
  `ui token create`, and `ui token revoke`.
- The Web UI can generate validated manifests for apps, networks, mail servers, and extension
  services, and can run host initialization and reconciliation. CLI command groups that are still
  preview stubs (`apps remove|status|start|stop|restart|logs`, `networks *`, `ports *`, `infra *`,
  and YAML outputs) are not exposed as fake UI actions; see the System page for the exact list.

## Running the UI

```bash
hostctl ui serve
hostctl ui serve --listen 127.0.0.1:9090 --idle-timeout 600
```

- If systemd passed a socket (`SD_LISTEN_FDS`), `ui serve` adopts FD 3. Otherwise it binds the
  `--listen` address, falling back to `ui.listen` in `@config/host.json`
  (default `127.0.0.1:9090`).
- `--idle-timeout <SECS>` overrides `ui.idleTimeoutSecs` (default `600`, `0` disables auto-shutdown).
  A watchdog polls every 15 seconds and shuts down after the idle window; Ctrl-C also stops the
  server.
- No host lock is held for the server's lifetime; mutations acquire the exclusive lock per action.

The generated UI units are:

```ini
# hostctl-ui.socket
[Unit]
Description=hostctl Web UI socket

[Socket]
ListenStream=127.0.0.1:9090

[Install]
WantedBy=sockets.target
```

```ini
# hostctl-ui.service
[Unit]
Description=hostctl Web UI
Requires=hostctl-ui.socket

[Service]
ExecStart=/opt/host/bin/hostctl ui serve
Environment=HOSTCTL_ROOT=/opt/host
MemoryMax=32M
Restart=no
```

The listen address comes from `ui.listen`, the executable path is `<root>/bin/hostctl`, and
`WantedBy=sockets.target` plus `Restart=no` keep idle RSS at zero. On a headless host, reach the UI
through an SSH tunnel without exposing it publicly:

```bash
ssh -N -L 9090:127.0.0.1:9090 deploy@your-vps
# then open http://127.0.0.1:9090
```

## Running in a container

The root `Dockerfile` packages `hostctl` (CLI + embedded Web UI) as an OCI-agnostic image that
builds and runs with Docker, Podman, Buildah, nerdctl, or Kaniko:

```sh
docker build -t hostctl:local .      # or: podman build -t hostctl:local .

# Default: bootstrap an empty root, then serve the Web UI
docker run --rm -p 127.0.0.1:9090:9090 \
  -e HOSTCTL_ADMIN_USER=admin -e HOSTCTL_ADMIN_PASSWORD='change-me-now' \
  -v hostctl-data:/opt/host hostctl:local

# Any arguments bypass the Web UI bootstrap and run the CLI directly
docker run --rm -v hostctl-data:/opt/host hostctl:local ui token list
```

- On first boot with an empty `/opt/host` volume, the entrypoint runs
  `hostctl system init --email "${HOSTCTL_ACME_EMAIL:-admin@example.com}"` before starting `ui serve`.
- `SPEC-01.R4` restricts `ui serve` to `127.0.0.1`, so the entrypoint binds it to
  `127.0.0.1:${HOSTCTL_UI_INTERNAL_PORT:-9091}` and `socat` forwards the published
  `${HOSTCTL_UI_PORT:-9090}`. Do not run `ui serve` as a raw container command and expect
  `-p` to reach it.
- `HOSTCTL_UI_IDLE_TIMEOUT` defaults to `0` in the container (no idle shutdown). Set it to a
  positive number of seconds if you want the container to exit after inactivity.
- The image runs as non-root UID/GID `10001:10001`, declares `VOLUME /opt/host`, and adds a
  healthcheck against `http://127.0.0.1:${HOSTCTL_UI_PORT:-9090}/api/v1/health`.
- Admin bootstrap works the same way as on a host: set `HOSTCTL_ADMIN_USER` and
  `HOSTCTL_ADMIN_PASSWORD` (remove the password variable once bootstrapped), or use `/setup`.
- The container cannot see the host's `systemd --user`, rootless runtime, or `hostctl-caddy`, so
  host-level actions such as `doctor`, Caddy reloads, and unit installation need the native host
  binary. The container is a portable way to run the CLI and Web UI against a mounted
  `HOSTCTL_ROOT`.
- On the System page, expect `doctor` checks to fail (`podman not found in PATH`,
  `systemctl not found`, etc.) and `Sync now` to stage the registry/routes but report
  `Failed to run podman exec for caddy validate: No such file or directory (os error 2)`. This is
  expected in the container, including from Windows Podman or Docker Desktop: the image has no
  host runtime CLI, systemd access, or Caddy container. The UI is still usable for config/token
  management and previewing the interface; use the native Linux binary for real host operations.

## Setting the admin password

Before first login, create an admin account:

```bash
hostctl ui password
printf '%s\n' "$UI_PASSWORD" | hostctl ui password --password-stdin
hostctl ui password --username admin --password-stdin
```

- Passwords are 8 to 512 characters and hashed with Argon2id (`m=19456, t=2, p=1`), stored in
  `@config/auth/users.json` with mode `0600`.
- Interactive mode prompts twice; mismatched entries fail with `Passwords do not match`.
- Success prints `Password set for admin user '<user>' (Argon2id, stored in <path>)`; `--json`
  returns `{username, updated}`.
- Alternatively, set `HOSTCTL_ADMIN_USER` and `HOSTCTL_ADMIN_PASSWORD` in the server environment to
  bootstrap an initial admin on startup. Remove the password variable after bootstrap.
- With no users configured, `ui serve` logs a warning pointing to `/setup` or `ui password`.

The `/setup` page is available only while no users exist. It is protected by a short-lived
`hostctl_setup_csrf` cookie (10 minutes) and creates the first admin with Argon2id hashing. Once a
user exists, `/setup` redirects to `/login`.

## Authentication and sessions

- `/login` accepts a username and password, verifies Argon2id, and sets the `hostctl_session`
  cookie: `HttpOnly`, `SameSite=Lax`, and `Secure` when the request is over HTTPS/forwarded HTTPS.
  Sessions are signed with the key in `@config/auth/session.key` (`0600`).
- Session lifetime is `ui.sessionTtlSecs` (default `43200` seconds, bounds 300–604800). Idle
  shutdown is governed separately by `ui.idleTimeoutSecs`.
- Failed logins are rate-limited per client IP (prefers `X-Forwarded-For`, then `X-Real-IP`, then
  the socket peer): 5 failures within 60 seconds trigger a cooldown of 60s, then 120s, then 300s.
  Blocked attempts return HTTP `429` with a `Retry-After` header.
- Unauthenticated GET requests to HTML pages redirect `303` to `/login?next=<path>` (or `/login`
  for `/`); unauthenticated API/non-GET requests receive `401` JSON
  `{"error":"unauthorized"}`.
- Logout is `POST /logout` with a valid session and CSRF token.
- Every state-changing session request must pass CSRF validation: `X-CSRF-Token` header or an
  `_csrf` field in `application/x-www-form-urlencoded` bodies. Multipart handlers validate `_csrf`
  themselves. Failures return `403` JSON `{"error":"csrf validation failed"}` for `/api/*` and
  plain text `CSRF validation failed` for UI routes.
- Responses carry strict security headers:
  `Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'`,
  `X-Content-Type-Options: nosniff`, and `X-Frame-Options: DENY`.

## Pages

| Page | What it does |
| :--- | :--- |
| **Dashboard** (`/`) | Host CPU/RAM/swap/disk/container metrics, health cards for services, databases, mail, and Caddy, plus network and extension summaries. Metrics refresh every 5 seconds via `GET /partials/metrics` (HTMX). |
| **Apps** (`/apps`) | Lists discovered static apps, web services, and mail servers. `/apps/new` generates a full static or service `app.json` manifest (plus optional `deployment.env`) from schema-aligned fields. `/apps/<name>` shows details, lets you edit manifest fields, deploy (static upload or service tag), roll back, start/stop/restart the unit, edit env vars, and stream logs over SSE at `/apps/<name>/logs/stream`. |
| **Routes** (`/routes`) | Shows compiled routes, whether the compiled output matches the active file, `Validate only` (`POST /routes/validate`, staging validation without touching active routes), and `Validate & Reload` (`POST /routes/reload`). |
| **Networks** (`/networks`) | Lists networks with members and default badges, and generates/removes network manifests as described in [Networks](/docs/guides/networks/). |
| **Databases** (`/databases`) | Installs engines, starts/stops/restarts engine units, triggers backups, provisions/drops/restores app databases with typed confirmations, shows masked connection info with explicit reveal, and lists backups. See [Databases and backups](/docs/guides/databases/). |
| **System** (`/system`) | Runs shared `doctor` prerequisite checks, initializes the host tree (same routine as `hostctl system init`, with typed `init` confirmation when forcing re-initialization), and runs full reconciliation (`sync`). |
| **Mail** (`/mail`) | Lists mail server manifests and installs/updates a UwUMail server using the same manifest building, conflict checks, and orchestration as `hostctl mail install`. Supports dry-run and requires typed `install` confirmation for real installs. |
| **Extensions** (`/extensions`) | Lists discovered `@extensions/*/extension.json` templates and materializes a new web service from one, equivalent to `hostctl ext apply`, with dry-run support. |
| **Settings** (`/settings`) | Host configuration form, public exposure controls, setup-panel fields, release/upload limits, deploy token management, and admin password change (current password + confirmation, Argon2id). |

Each form includes the session CSRF token. Redirects after form posts carry a flash message.

## Generating manifests in the UI

`GET /apps/new` / `POST /apps` is the structured manifest generator for static apps and web services:

- **Static apps** (`@statics/<name>/app.json`): `enabled`, `domains`, `root`, `index`,
  `wwwRedirect` (`none`, `to-apex`, `to-www`), `spa`, `compression`, custom `headers`, and `subpaths`
  referencing existing services (`stripPrefix` / `websocket` flags).
- **Web services** (`@web-services/<name>/app.json`): `enabled`, `domains`, `image`,
  `internalPort`, `websocket`, `compression`, `headers`, `networks` (`name` or `name=alias`),
  optional per-app `database` (`postgres` or `mariadb` with default `<name>_db`), `health` path and
  interval/timeout/startup timeout, `resources` memory/CPUs, `publishHostPort`/`publishBind`, and
  `envFile`.
- **Environment**: optional `KEY=value` lines are written to the configured env file (default
  `deployment.env`) with mode `0600`. Submitted values are never echoed back into HTML on error.
- **Safety**: field syntax, references, and cross-manifest conflicts (duplicate names/domains or
  invalid subpath/network/database references) are validated before any directory or file is
  written. Successful creation then runs a staging sync (`sync_root(root, false)`).

Other manifest-generating UI flows reuse the same domain implementations as their CLI counterparts:
networks (`/networks`), mail servers (`/mail/install`), extension services (`/extensions/apply`),
database engines (`/databases/:engine/install`), and host initialization (`/system/init`).
Database connection strings are masked by default; revealing one is an explicit request to
`GET /databases/connection/<app>?reveal=1`, which returns `Cache-Control: no-store` and is audited.

## Environment variables and secrets

- The app detail page links to `/apps/<name>/env` (`GET`/`PUT`) to edit
  `@web-services/<name>/deployment.env`.
- HTML never renders secret values: the editor lists key names and masked placeholders only.
  Revealing a single value is an authenticated `GET /apps/<name>/env?reveal=<key>` request that
  returns `{"key": ..., "value": ...}` JSON.
- Leaving a field blank keeps the existing value; edits are validated and written atomically with
  mode `0600`.
- Provisioned app database passwords are masked in the Databases page and in
  `GET /databases/connection/<app>` by default; explicit reveal uses `?reveal=1`, is audited, and is
  never cached (`Cache-Control: no-store`).

## Admin password change

The Settings page includes a password change form (`POST /settings/password`) that requires the
current password, a new password, and confirmation. The new password must satisfy the same
length/strength rules as `ui password`; the Argon2id hash is written atomically under the host lock
(`0600`), and neither password is written to HTML, logs, or the audit record.

## Settings

### Host configuration

`POST /settings` edits the values in `@config/host.json`:

- `acmeEmail`, `acmeStaging`
- `caddyImage`, `caddyMemoryLimit`
- `releaseRetention`, `staticRetention`, `maxUploadMb`
- `ui.idleTimeoutSecs`, `ui.sessionTtlSecs`
- `ui.publicExposure.enabled`, `domain`, and allowed CIDRs

After validation and conflict checks, hostctl saves the config and runs a registry/routes staging
sync (`sync_root(root, false)`). If public exposure settings changed, it also calls the Caddy reload
helper and appends `; routes reloaded` or `; routes reload failed: <err>` to the `Settings saved`
flash. Otherwise a staging failure appends `; registry sync failed: <err>`. No Caddy swap/reload
happens unless public exposure changed.

### Setup-panel snippet

The settings page also edits the `setup` block used to generate copy-paste onboarding snippets:
form fields `setup_panel_url`, `setup_deploy_token` (masked placeholder `••••`, cleared with
`setup_deploy_token_clear`), `setup_ssh_host`, `setup_ssh_user`, `setup_ssh_key` (CRLF normalized,
cleared with `setup_ssh_key_clear`), `setup_hostctl_user`, `setup_hostctl_root`, `setup_runtime`
(`podman` or `docker`; anything else fails with
`Unsupported runtime '<x>' (expected podman or docker)`), `setup_version`, and `setup_rust_log`.
Saving runs a staging sync and flashes `Setup settings saved` (with `; registry sync failed: ...`
on failure).

## Public exposure

By default the UI listens only on `127.0.0.1` and is reached through an SSH tunnel. To publish it
through Caddy:

```bash
hostctl ui enable-public --domain panel.example.com
hostctl ui enable-public --domain panel.example.com --allow-cidr 203.0.113.0/24 --allow-cidr 198.51.100.10/32
hostctl system sync
```

- `ui enable-public` validates the config/conflicts, saves `ui.publicExposure` with the domain and
  optional allowed CIDRs (repeatable; omit to allow all), runs a staging-only sync, and prints
  `Public Web UI exposure enabled for '<domain>'` with `  Allowed CIDRs: ...` when set. It does
  **not** reload Caddy, even though it prints the stale hint
  `Run 'hostctl sync' (or reload routes in the UI) to apply Caddy routes.` Run `hostctl system sync`
  (or reload routes from the UI) afterward so Caddy swaps and reloads the generated routes.
- The compiled Caddyfile appends the UI route block last. When the allowlist is non-empty, the UI
  route is wrapped in a `@blocked not remote_ip <cidrs>` guard that rejects other clients.
- `ui disable-public` resets `ui.publicExposure` to disabled, performs the same staging-only sync,
  and prints `Public Web UI exposure disabled (localhost/SSH tunnel only)`. Apply with
  `hostctl system sync` as well.
- `--json` returns `{enabled, domain, allowedCidrs}` for enable and `{enabled: false}` for disable.
- Public exposure requires the existing Caddy container on `public-web` and a route to
  `host.containers.internal:<ui.listen port>`, so `host.containers.internal` must resolve to the
  host from inside the Caddy container.

Prefer restricting `--allow-cidr` to your office/VPN ranges or keeping the SSH tunnel workflow.
See [Routing and TLS](/docs/guides/routing-and-tls/) for how the UI block is compiled.

## Deploy tokens in the UI

The Settings page can also create and revoke deploy tokens using the same token store as the CLI.
A newly created token is displayed once on the settings page; copy it immediately. Scopes follow
the same rules described in [CI/CD deploys](/docs/guides/ci-cd/): wildcard for admin/status and
all-app deploys, or scoped to specific apps.
