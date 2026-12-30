---
title: Web services
description: Run containerized HTTP services from @web-services with native systemd units, health checks, and rollback.
---

Web services live under `@web-services/<name>/` with an `app.json` manifest and an optional
`deployment.env` file for secrets. Each deployed service becomes a native systemd user unit that
invokes the configured OCI runtime.

## Manifest

`/opt/host/@web-services/api/app.json`:

```json
{
  "schemaVersion": 1,
  "name": "api",
  "type": "service",
  "enabled": true,
  "domains": ["api.example.com"],
  "image": "ghcr.io/acme/api:v1",
  "internalPort": 3000,
  "protocol": "http",
  "websocket": false,
  "compression": true,
  "networks": [
    { "name": "public-web", "alias": "api" },
    { "name": "database" }
  ],
  "database": { "engine": "postgres", "name": "api_db" },
  "health": {
    "path": "/health",
    "intervalSecs": 30,
    "timeoutSecs": 5,
    "startupTimeoutSecs": 90
  },
  "resources": { "memory": "192m", "cpus": 0.5 },
  "publishHostPort": false,
  "publishBind": "127.0.0.1",
  "envFile": "deployment.env"
}
```

| Field | Required | Default | Notes |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | Lowercase slug; matches directory name; reserved names rejected |
| `type` | yes | — | `"service"` |
| `enabled` | yes | — | Disabled services are excluded from routing; manifest is still discovered |
| `image` | yes | — | OCI image reference (3–512 chars) |
| `internalPort` | yes | — | Port the process listens on inside the container (`1..=65535`) |
| `networks` | yes | — | At least one `{ "name", "alias"? }`; networks must exist |
| `domains` | no | `[]` | Public hostnames routed to the service; omit for a private service |
| `protocol` | no | `"http"` | Only `"http"` is valid in schema version 1 |
| `websocket` | no | `false` | Accepted typed flag; Caddy `reverse_proxy` handles WebSocket upgrades |
| `compression` | no | `true` | Emit `encode zstd gzip` in the Caddy route |
| `headers` | no | `{}` | Additional validated response headers |
| `database` | no | `null` | `{ "engine": "postgres" \| "mariadb", "name" }`; makes the unit depend on `hostctl-db-<engine>.service` |
| `health` | no | `null` | HTTP health check path and timings (`path` required; defaults 30/5/90s) |
| `resources.memory` | no | `"192m"` | Container memory limit passed to the runtime as `--memory` |
| `resources.cpus` | no | `0.5` | CPU limit passed as `--cpus` (`0.05..=4.0`) |
| `publishHostPort` | no | `false` | Host-port publishing is not wired end-to-end in the preview; leave `false` |
| `publishBind` | no | `"127.0.0.1"` | `"127.0.0.1"` or `"0.0.0.0"`; only relevant with `publishHostPort` |
| `envFile` | no | `"deployment.env"` | Env file name inside `@web-services/<name>/`, passed as `--env-file` |

Services without `domains` are reachable only from networks they join — Caddy will not create a
public route.

:::caution[Host port publishing]
The schema accepts `publishHostPort`/`publishBind` and conflict validation rejects duplicate host
ports, but the preview's `hostctl ports` commands are `Unsupported` placeholders and the service
unit renderer does not substitute an allocated port. Use Caddy domains and shared networks instead.
:::

## Secrets

Secrets belong in `@web-services/<name>/deployment.env`, referenced by `envFile`. The unit passes
this file to the runtime with `--env-file <root>/@web-services/<name>/<envFile>`. Keep it mode
`0600` and create it before deploying if the application expects variables (Docker/Podman fail if
the referenced env file is missing):

```sh
install -m 0600 /dev/null /opt/host/@web-services/api/deployment.env
```

The Web UI provides a masked environment editor (`/apps/<name>/env`). Initial HTML renders only key
names and blank inputs; clicking **Reveal** fetches one value over the authenticated
`GET /apps/<name>/env?reveal=<key>` endpoint. Saving writes the file atomically with mode `0600`,
and a blank field keeps the existing value. Never commit real secrets; CI should write them to the
host over SSH or the Web UI.

## Sync and deploy

```sh
hostctl system sync
hostctl apps deploy api --tag v1
```

`system sync` validates manifests and conflicts and compiles/stages routes. It does **not** generate,
install, or start service units, and it does not deploy an image. Run `system sync` after deploy to
update the registry and reload the Caddy route for `api.example.com`.

`apps deploy <name> [--tag <tag>]` for a service:

1. Validates `@web-services/<name>/app.json`. If `--tag` is supplied, it replaces the tag portion
   of the current image reference (preserving the repository and registry port); without `--tag`
   the manifest image is deployed as-is. `--dry-run` returns the target image/release without
   pulling or mutating anything.
2. Pulls the target image with the configured runtime **before** touching the manifest, unit, or
   running container. If the pull fails, nothing changes.
3. Writes the updated `image` into `app.json` atomically, renders
   `hostctl-svc-<name>.service`, stages it under `@units/services/`, installs it into the systemd
   user directory, runs `systemctl --user daemon-reload`, and restarts the unit.
4. Polls health by checking the unit is active and running `wget -qO- http://127.0.0.1:<internalPort><health.path>`
   inside the container via the runtime, up to `health.startupTimeoutSecs` (default 90s). Without a
   `health` block, deploy succeeds once the unit is active (checked for up to 5s).
5. On failure, restores the previous `app.json` and unit, reloads systemd, restarts the service,
   and verifies it again. A successful rollback returns exit code 5 (`deploy rolled back`); a failed
   rollback returns exit code 6. CLI and API deploys always follow this gate; the CLI's `--force`
   flag is currently ignored for service deploys.
6. Appends a record (`healthy`, `rolled_back`, or `rollback_failed`) to
   `@web-services/<name>/releases.json`, trimming the oldest records beyond `releaseRetention`
   (default 5). On CLI success the registry is refreshed; the Web UI/API then perform a best-effort
   route/registry staging refresh.

If no `health` is configured, configure one when you need application-level readiness detection.

## Day-to-day commands

```sh
hostctl apps list
hostctl apps list --type-filter service
hostctl apps scan --json
hostctl apps rollback api                          # previous healthy release
hostctl apps rollback api --to <tag-or-image>      # explicit healthy release
```

Service rollback loads `releases.json`, picks the most recent healthy record whose image differs
from the current `app.json` image (or resolves `--to` against a recorded image or image tag on the
current repository), then runs the same pull/update/restart/health pipeline.

In the v0.1 preview, these CLI subcommands are placeholders that return `Unsupported`
(`apps remove` checks confirmation first and exits with code 8 if it is missing or mismatched):

```text
hostctl apps status <name>
hostctl apps start <name>
hostctl apps stop <name>
hostctl apps restart <name>
hostctl apps logs <name> [-f] [-l N] [--since TIME]
hostctl apps remove <name> [--yes --confirm <name>]
```

For lifecycle control and logs, use the Web UI (App detail → Service actions / Live logs) or systemd
directly:

```sh
systemctl --user status hostctl-svc-api
systemctl --user restart hostctl-svc-api
journalctl --user -u hostctl-svc-api -f
```

The Web UI's Start/Stop/Restart buttons call `systemctl --user` on `hostctl-svc-<name>.service`.
Removing an app is not implemented in the preview; `apps remove` validates confirmation (exit
code 8 when missing or mismatched) and then returns `Unsupported`.

## Resource guidance

- Keep one primary service small: the reference Node.js image caps the V8 heap with
  `NODE_OPTIONS="--max-old-space-size=160"` and CI runs `pnpm deploy --prod`.
- Defaults (192 MB / 0.5 CPU) fit the 1 GB budget; see [Architecture](/docs/reference/architecture/).
- Prefer `domains` and shared networks over host ports.

## Next

- [Routing and TLS](/docs/guides/routing-and-tls/)
- [Databases and backups](/docs/guides/databases/)
- [CI/CD deploys](/docs/guides/ci-cd/)
