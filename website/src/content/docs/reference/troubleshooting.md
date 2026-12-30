---
title: Troubleshooting
description: Diagnose hostctl failures by exit code, recover from failed deploys and Caddy reloads, and fix common host, UI, database, and mail issues.
---

Start with the exit code and error text. Without `--json`, CLI errors print `Error: ...` to stderr.
With `--json`, errors are printed to stderr as `{"error": "...", "exit_code": N}`.

## Exit code reference

| Code | Meaning | Typical cause |
| :---: | :--- | :--- |
| `0` | Success | — |
| `1` | General error | I/O or runtime failure, `NotFound`, `AlreadyExists`, `Unsupported` stub |
| `2` | Validation error | Invalid manifest/schema/host config, cross-manifest conflict, path traversal |
| `3` | Dependency conflict | Resource still has active dependents |
| `4` | Lock contention | Another hostctl mutation holds `@runtime/locks/hostctl.lock` |
| `5` | Deploy rolled back | Service failed to become healthy; previous version restored |
| `6` | Rollback failed | Service failed AND restoring the previous version failed |
| `7` | Caddy reload failed | Validation, swap, or reload against `hostctl-caddy` failed |
| `8` | Confirmation required | Destructive command missing `--yes` or a matching `--confirm` |

## Diagnostic commands

```bash
hostctl system doctor --verbose
hostctl system doctor --json
hostctl apps list --type-filter all
hostctl routes show
hostctl routes validate
hostctl db list
hostctl mail list
hostctl ext list
```

- `system doctor` checks the runtime (Podman ≥ 4.9 or Docker ≥ 20.10), `systemctl --user`, lingering,
  `net.ipv4.ip_unprivileged_port_start <= 25`, swap, disk space, journald `SystemMaxUse=100M`, and
  UFW rules. It exits `1` when any check fails.
- `routes show --format json` reports `compiled`, `active`, and `matchesActive`, so you can see
  whether Caddy is serving the current compiled routes.
- Prefer `--root <PATH>` or `HOSTCTL_ROOT` consistently. If commands report `Host config not found at
  .../@config/host.json`, you are probably pointed at a different root than the one you initialized
  with `system init`.

## Container image

The root `Dockerfile` builds an OCI-agnostic image (Docker, Podman, Buildah, nerdctl, Kaniko) with
the entrypoint script handling first-boot initialization and the Web UI proxy.

- **`-p 9090:9090` does not reach the Web UI**: `ui serve` is restricted to `127.0.0.1` by
  `SPEC-01.R4`. Use the default entrypoint (it runs `ui serve` on
  `HOSTCTL_UI_INTERNAL_PORT=9091` and `socat` forwards `HOSTCTL_UI_PORT=9090`), rather than passing
  `ui serve` as an explicit command. If you override `HOSTCTL_UI_PORT`, publish that same port.
- **Permission denied writing `/opt/host`**: the image runs as UID/GID `10001`. Use a named volume
  (`-v hostctl-data:/opt/host`), a bind mount owned by `10001:10001`, or Podman's `:U` suffix
  (`--volume ./host:/opt/host:U`).
- **System sync reports `Failed to run podman exec for caddy validate: No such file or directory (os error 2)`**:
  expected when running in a container. `system sync` updates `@runtime/registry.json` and stages
  `routes.caddy` in the mounted `/opt/host` volume, then validates/reloads Caddy with
  `<runtime> exec hostctl-caddy caddy ...`. The image contains only `hostctl` — no `podman`
  binary, runtime socket, or `hostctl-caddy` container — so that spawn fails and the UI keeps the
  staged registry/routes while showing the red Caddy-reload banner. This also applies when running
  from Windows Podman or Docker Desktop: the container cannot see the Podman machine's host
  systemd/runtime or Caddy container. Run `system sync` with the native Linux binary for real
  Caddy updates.
- **`hostctl doctor` fails inside the container**: expected for checks that inspect the host
  (`systemctl --user`, lingering, `sysctl`, `ufw`, journald, rootless runtime). The UI shows
  `podman not found in PATH`, `systemctl not found`, and similar messages because the image ships
  only hostctl; swap/disk checks reflect the container runtime's view (for example the Podman
  machine), not your Windows host. The Web UI remains usable for local CLI/config/token work and
  UI exploration. Run `doctor` with the native binary on the Linux host for real prerequisite
  checks.
- **Web UI warns that no admin exists**: set `HOSTCTL_ADMIN_USER` and `HOSTCTL_ADMIN_PASSWORD` on
  first run, open `/setup`, or run
  `docker exec <container> hostctl ui password --username admin --password-stdin`.
- **Container stops after inactivity**: the container default is `HOSTCTL_UI_IDLE_TIMEOUT=0`
  (disabled). If you set a non-zero timeout, the Web UI exits after that idle window.
- **Healthcheck fails**: inspect `docker logs` / `podman logs`. The healthcheck calls `curl` on
  `http://127.0.0.1:${HOSTCTL_UI_PORT:-9090}/api/v1/health` through the container proxy. Podman's
  default OCI image format ignores Docker `HEALTHCHECK` metadata; use `podman build --format docker`
  if you want `podman ps` to report container health.

## Host initialization and prerequisites

### `system init` says the root is already initialized

`Already initialized at <path> (use --force to reinitialize)` (exit `1`). Re-run with `--force` only
if you intend to overwrite `@config/host.json`, `@config/Caddyfile`, and the default network
manifests. Other state under the root is not cleared by `--force`.

### Missing Caddy container or failed Caddy commands

`system init` writes the base `@config/Caddyfile` but does **not** install or start a Caddy unit in
the preview. Routing runs:

```bash
<runtime> exec hostctl-caddy caddy validate ...
<runtime> exec hostctl-caddy caddy reload --config /etc/caddy/Caddyfile
```

If those fail, verify from the deploy user's session that a container named `hostctl-caddy` exists,
is running, is attached to `public-web` with alias `caddy`, has ports `80`/`443` (and `443/udp`)
published, and mounts:

- `@statics` at `/srv/sites` (read-only)
- `@config/Caddyfile` at `/etc/caddy/Caddyfile` (read-only)
- `@config/generated` at `/etc/caddy/generated` (read-only)
- `@data/caddy` at `/data` and `@data/caddy-config` at `/config`

See [Routing and TLS](/docs/guides/routing-and-tls/#the-caddy-container) for the container
expectations and environment variables. Also run `hostctl system doctor` to verify the runtime and
`systemctl --user`.

### UI units or lingering are missing

`system init` installs `hostctl-ui.socket` and `hostctl-ui.service` in the systemd user directory
(skipped on non-Unix platforms unless `HOSTCTL_SYSTEMD_USER_DIR` is set) but does not enable linger.
Run `sudo loginctl enable-linger "$USER"`, then re-check with `hostctl system doctor`.

### Doctor failures

| Failed check | Fix |
| :--- | :--- |
| OCI runtime missing/too old | Install Podman ≥ 4.9 or Docker ≥ 20.10; set `runtime.kind` in `@config/host.json` |
| `systemd --user` unavailable | Run as a normal user with a systemd user session, not inside a container without systemd |
| Linger missing | `sudo loginctl enable-linger "$USER"` |
| `ip_unprivileged_port_start` | Set `net.ipv4.ip_unprivileged_port_start = 25` (or lower) via `sysctl` |
| Swap < 1 GB | Add at least 1 GB of swap |
| Disk space low | Free space so more than 20% or 5 GB is free |
| Journald cap | Set `SystemMaxUse=100M` in `/etc/systemd/journald.conf` and restart journald |
| UFW rules | Allow `22`, `80`, `443`, `25`, `465`, `587`, `993`, optionally `4190`; deny `5432`, `3306`, `9090` |

## Lock contention (exit 4 / HTTP 409)

CLI: `Failed to acquire exclusive lock within <N>s` or `Lock not available (non-blocking)`.
UI/API: `409` with `Host is busy; could not <action>`. The UI acquires the mutation lock
non-blockingly.

- Another deploy, sync, route reload, database action, or UI mutation is in progress.
- Wait for it to finish, or increase the CLI wait with `--lock-timeout <SECS>` (default 5).
- Do not delete the lock file or kill a process mid-mutation. If a process crashed, verify no
  `hostctl` operation is still running, then retry.

## Validation errors (exit 2 / HTTP 400)

Validation is fail-closed and happens before mutations. Common causes:

- **Unknown field**: every schema sets `additionalProperties: false`. Remove typos or fields not in
  [Manifest schemas](/docs/reference/manifests/).
- **Directory/file name mismatch**: `name` must match `@statics/<name>`, `@web-services/<name>`,
  `@networks/<name>.json`, `@infrastructure/mail/<name>`, and `@extensions/<name>`.
- **Duplicate resource or domain**: names must be unique across statics, services, and mail servers;
  domains must be unique across enabled statics, enabled services, enabled mail hostnames, and the
  public UI domain. Rename the app or change the conflicting domain.
- **Network reference errors**: every referenced network must exist and be enabled. Service subpath
  targets must be enabled services with an `internalPort` that joins `public-web`. A service with
  public domains must join `public-web`.
- **Database reference errors**: a service with `database` must reference an installed, enabled
  engine and join that engine's network. Database networks must never be `public-web`; if
  `@networks/<engine-network>.json` exists but is not internal, `db install` fails with
  `Database network '<name>' must be internal (CONST-12)`.
- **Mail conflicts**: only one enabled mail server is allowed. A second enabled install fails with
  `Mail server '<name>' conflicts with enabled mail server '<other>' (fixed ports 25/465/587/993;
  SPEC-02.R10)`.
- **Port collisions**: `@runtime/ports.json`, when present, is checked for host-port collisions.

Fix the manifest or host config, then run `hostctl system sync` (or reload routes from the UI).
`routes show` and `system sync --dry-run` are safe ways to test without mutating state.

## Caddy validation or reload failed (exit 7 / HTTP 502)

The routing pipeline is stage → validate → backup → swap → reload:

- `Caddy validation failed; live routes unchanged` means `caddy validate` rejected
  `routes.caddy.tmp`. The active `routes.caddy` was not touched and the staging file was removed.
  Run `hostctl routes show` and `hostctl routes validate` to inspect the compiled output. Typical
  causes are a missing `hostctl-caddy` container, a broken base `/etc/caddy/Caddyfile`, or a Caddy
  error reported on stderr.
- `Caddy reload failed; previous routes restored ...` means the new file was swapped in and
  `caddy reload` failed. hostctl restores `routes.caddy.bak` (or removes a first-time active file)
  and attempts a second reload. The error message includes whether restore and restore-reload
  succeeded. `@config/generated/routes.caddy.bak` holds the last known-good routes.
- `hostctl system sync` writes the registry and stages routes before attempting Caddy. On a Caddy
  failure it still keeps the registry and `routes.caddy.tmp`, exits `7`, and reports the error in
  `caddyError`. Fix Caddy, then run `hostctl routes reload` or `hostctl system sync`.
- `ui enable-public` and `ui disable-public` only stage routes (`sync_root(root, false)`); they do
  not reload Caddy. Run `hostctl system sync` (or `POST /routes/reload` in the UI) to apply changes.
- `routes reload --force` does not bypass validation; `--force` is a compatibility no-op.

## Deploy failures

### Service deploy failed and rolled back (exit 5)

A service deploy validates, resolves the tag against the manifest image, pulls the new image,
atomically updates `app.json`, renders and installs `hostctl-svc-<name>.service`, runs
`daemon-reload`, restarts the unit, and polls the health check inside the container:

```text
wget -qO- http://127.0.0.1:<internalPort><health.path>
```

If the unit does not become active or the health check fails within `startupTimeoutSecs` (default
`90`, or the manifest's `health.startupTimeoutSecs`), hostctl restores the previous manifest bytes
and previous unit, restarts, and health-checks again. On success it records `rolled_back` in
`@web-services/<name>/releases.json` and exits `5` with a message like
`Service '<name>' failed to deploy '<image>': ...; rolled back to '<previous>'`.

What to check:

- The new image actually listens on `<internalPort>` and returns a 2xx response at `health.path`
  from inside the container. `wget` must exist in the image if a `health` block is configured.
- `systemctl --user status hostctl-svc-<name>` and
  `journalctl --user -u hostctl-svc-<name>` for restart/crash logs.
- Re-deploy a known-good tag or run `hostctl apps rollback <name>` to select the previous recorded
  healthy release.

`--force` is accepted for static deploy parity; it does **not** bypass the service health gate.

### Rollback failed during a deploy (exit 6)

`Service '<name>' failed to deploy '<image>': ...; rollback to '<previous>' also failed: ...`
indicates both the new version and the restore/restart/health-check of the previous version failed.
The release history records `rollback_failed`. The manifest and unit were restored, but the
previous image may not be runnable (for example, it was removed from the registry or the host is out
of disk/memory). Diagnose with `systemctl --user status` / `journalctl --user`, free resources or
restore image availability, then run:

```bash
hostctl apps rollback <name> --to <previous-tag>
```

If the unit itself is broken, inspect `hostctl-svc-<name>.service` and its dependencies, then retry
a deploy/rollback.

### Service deploy validation errors

| Error | Fix |
| :--- | :--- |
| `App '<name>' is a static app; use --from for static deployments` | Use `apps deploy <name> --from <dir\|archive>` for static apps |
| `Web service '<name>' not found at ...` | Create `@web-services/<name>/app.json` first |
| `Invalid image tag ...` | Tags must be 1–128 chars, `[A-Za-z0-9_][A-Za-z0-9._-]*`, and must not contain `..` |
| `Service directory '<name>' does not match manifest name '<name>'` | Align directory and `name` |

### Static deploy rejected

| Error | Fix |
| :--- | :--- |
| `Static app '<name>' requires --from <directory\|archive>` | Pass `--from` with a built directory or archive |
| `App '<name>' is a web service; use --tag for service deployments` | Use `apps deploy <name> --tag <tag>` |
| `Static app '<name>' not found at ...` | Create `@statics/<name>/app.json` first |
| `Unsupported archive format for '...': expected .tar.gz, .tgz, .tar, or .zip` | Use a supported extension |
| `Archive '...' is ... bytes, exceeding maxUploadMb limit (<N> MB)` | Reduce archive size or raise `maxUploadMb` |
| `Archive entry uses absolute path: ...` / `contains '..' traversal` / drive-prefixed path | Rebuild the archive from the build directory root with relative paths |
| `Symlink target is absolute` / escapes staging root / symlinks unsupported on this platform | Avoid symlinks in the archive |
| `Source directory contains unsupported special file: ...` | Remove sockets/FIFOs/devices from the source directory |
| `Static app '<name>' has no releases` / `Release '<id>' not found` / `No previous release exists` | Deploy a release first or pass an existing release id to `--to` |
| `Static app '<name>' has no active release to roll back from` | Deploy before rolling back |

Static rollback only flips `current` to the selected release; it does not reload Caddy. No Caddy
reload is required because the Caddy root path is `/srv/sites/<app>/current/...`.

## Web UI and authentication

### No users / cannot sign in

- With no users, open `/setup` (available only while no users exist; protected by the short-lived
  `hostctl_setup_csrf` cookie) or run `hostctl ui password`.
- Passwords are 8–512 characters, hashed with Argon2id (`m=19456, t=2, p=1`), and stored in
  `@config/auth/users.json` (`0600`).
- `HOSTCTL_ADMIN_USER` / `HOSTCTL_ADMIN_PASSWORD` in the server environment bootstrap the first
  admin only when no user exists. Remove the password variable after bootstrap.
- Invalid credentials return `401` with `Invalid username or password.`
- `csrf` mismatch on `/setup` returns `403` `Security token expired; please try again.` Reload
  `/setup` to obtain a fresh cookie/token.
- Passwords that do not match confirm must match in setup; `Passwords do not match.`
- An already-configured host redirects `/setup` to `/login`.

### Rate limited (`429` / `Retry-After`)

Five failed logins (or setup attempts) within 60 seconds trigger a per-IP cooldown of 60s, then 120s,
then 300s (subsequent escalations stay at 300s). Wait for `Retry-After` seconds. The client IP is
taken from `X-Forwarded-For`, then `X-Real-IP`, then the socket peer; make sure your reverse proxy
is trusted and configured to overwrite these headers.

### `403 CSRF validation failed`

Session-authenticated mutations must send `X-CSRF-Token` or `_csrf` in a
`application/x-www-form-urlencoded` form (multipart handlers validate `_csrf` themselves). Reload
the page to get a fresh token from the session. HTML forms include the hidden field automatically.
API requests using `Authorization: Bearer <token>` are exempt from CSRF.

### Public UI not reachable

- `ui enable-public` saves `ui.publicExposure`, stages registry/routes only, and does not reload
  Caddy. Run `hostctl system sync` or reload routes in the UI.
- Verify the `hostctl-caddy` container and that `host.containers.internal` resolves the host from
  inside it.
- If `allowedCidrs` is non-empty, the compiled Caddy block rejects clients outside those ranges. Use
  `--allow-cidr` with your real IP/VPN range or omit it to allow all.
- `ui disable-public` restores localhost/SSH tunnel only; use `ssh -N -L 9090:127.0.0.1:9090
  deploy@your-vps` to reach the default listen address.

### UI shuts down or does not stay running

`ui serve` exits after `ui.idleTimeoutSecs` (default 600; `0` disables) without requests, mutations,
or active SSE streams (polled every 15 seconds). This is expected zero-idle behavior. Session
lifetime is separate (`ui.sessionTtlSecs`, default 43200). Restart via the socket or `ui serve`.

### Env reveal and settings issues

- HTML never shows secret values; `GET /apps/<name>/env?reveal=<key>` returns JSON only for an
  authenticated session. Leaving an env field blank keeps the existing value.
- Settings save validates `@config/host.json` and conflicts before writing. `setup_runtime` accepts
  only `podman` or `docker`; anything else fails with
  `Unsupported runtime '<x>' (expected podman or docker)`.
- Changing public exposure in `/settings` triggers the Caddy reload path and appends `; routes
  reloaded` or `; routes reload failed: <err>` to `Settings saved`. Other settings only stage.

## Databases and backups

### Engine not installed or disabled

`Database engine '<engine>' is not installed at ... (run 'hostctl db install <engine>')` (exit `1`).
Install it first. `Database engine '<engine>' is disabled` (exit `2`) means the manifest exists but
`enabled` is `false`; set it to `true` or reinstall.

### Second engine rejected on low-RAM host

When total RAM is below 1536 MB and another engine is already enabled, `db install` fails with a
low-RAM guard message. Pass `--force` only if you accept the memory impact; both engines are
otherwise bounded and never published on host ports.

### Provisioning conflicts

- `Database already provisioned for app '<app>'` (exit `1`): `db drop` it first or choose a
  different app.
- `Database name '<db>' is already provisioned on '<engine>'`: choose a different `--db` name.
- A `db backup.externalHook` must be an absolute, existing executable file outside `@statics/*` and
  `@web-services/*`; otherwise validation fails (exit `2`).

### Destructive DB commands rejected (exit 8)

`db restore` and `db drop` require both `--yes` and an exact `--confirm` value:

```bash
hostctl --yes db restore postgres /opt/host/@data/backups/postgres/postgres-20261230-020000.sql.gz --confirm postgres
hostctl --yes db drop api --engine postgres --confirm api
```

- The CLI `db restore` file path can be any accessible backup file; `restore_engine` returns
  `Backup file not found: ...` if it is missing. The Web UI restricts restores to files inside that
  engine's backup directory and returns `Backup file must reside in the engine backup directory` for
  paths outside it.
- Before restoring, hostctl takes a `pre-restore` safety snapshot without pruning or hooks.
- In the UI, typed confirmation must match the engine (restore) or app name (drop).

### Backup or restore container failure

Backups run `pg_dumpall` or `mariadb-dump` inside the engine container and write
`@data/backups/<engine>/<engine>-YYYYMMDD-HHMMSS.sql.gz` with mode `0600`. If the engine container is
not running or the runtime exec fails, the CLI reports the runtime error (usually exit `1`). Check
`systemctl --user status hostctl-db-postgres` (or `mariadb`) and `journalctl --user -u
hostctl-db-<engine>`, start the unit from the UI or `systemctl --user start`, then retry. External
hook failures cause the backup command to fail; check the hook's exit status and stderr.

If you changed `backup` settings in `@config/host.json`, they override manifest backup fields. Run
`db backup <engine>` manually to test.

## Mail server

- First install requires `--hostname` and at least one `--domain`; otherwise validation fails with
  `--hostname is required on first mail install` or `at least one --domain is required on first mail
  install`.
- The hostname must not appear in `domains`; both must be non-wildcard FQDNs. `proxyPort` must not
  be `25`, `465`, `587`, `993`, or `4190`. `trustedProxies` accepts bare IPs/CIDRs only, not
  hostnames. Do not trust a broad bridge subnet because Caddy has no fixed address.
- A second enabled mail server fails (see above); only one enabled mail server is supported due to
  fixed host ports. Disable/remove the existing server before installing another.
- Network errors: `Mail server '<name>' references unknown or disabled network '<network>'
  (SPEC-02.R6)`; enable/create the network or use `public-web`.
- Host prerequisites: `net.ipv4.ip_unprivileged_port_start <= 25`, UFW/provider firewall allowing
  `25/465/587/993` (+ `4190` if ManageSieve), DNS MX/SPF/DKIM/DMARC/PTR and autoconfig records. TLS
  with `tlsMode: "acme"` needs reachable ACME validation; use `--tls-mode self-signed` for testing.
- Logs: `mail install` prints a stale `<runtime> logs -f hostctl-mail-<name>` hint. Use
  `journalctl --user -u hostctl-mail-<name> -f` or the runtime's logs for `hostctl-mail-<name>`.
- Backups: stop the container first (`systemctl --user stop hostctl-mail-<name>.service`), archive
  `/opt/host/@data/mail/<name>/`, then start it again.

## Networks, extensions, and preview stubs

- `networks` CLI subcommands return `Unsupported` (exit `1`). Manage networks from the `/networks`
  Web UI page or by editing `@networks/<name>.json`. Deleting a network in the UI returns `409` when
  enabled services or enabled database engines (`db:<engine>`) still reference it, and `404` when the
  manifest does not exist. Remove members first.
- `ext apply` materializes only data: `@web-services/<name>/app.json` and an empty `0600` env file if
  missing. It does not start containers or install units; run `hostctl system sync` after reviewing
  the generated manifest. It fails on existing resource names, disabled extensions, or cross-manifest
  conflicts before writing anything.
- Preview stub namespaces: `apps status|start|stop|restart|logs|remove`, all `networks`, all `ports`,
  and all `infra` subcommands exit `1` with `Unsupported`. `apps remove` and `networks remove`
  validate `--yes --confirm <name>` first (exit `8` on failure) before returning `Unsupported`.
  `--format yaml` returns `YAML output is not supported; use --json` on scan/list/show/validate
  commands that accept it.
- Hints printed by `system init`, `ext apply`, `mail install`, and `ui enable-public` may show
  ungrouped command names (`hostctl doctor`, `hostctl sync`). Use the grouped equivalents:
  `hostctl system doctor`, `hostctl system sync`, and `journalctl --user ...`.
- Several commands ignore global `--dry-run`: `system init`, `system doctor`, `ui password`,
  `ui enable-public`, `ui disable-public`, `ui token create`, and `ui token revoke`. Do not use
  `--dry-run` with those as a safety check; review config/arguments instead.
