---
title: Quick start
description: Initialize a host, deploy a static site, and run a health-checked web service with hostctl.
---

This walkthrough uses the actual grouped CLI of the v0.1 preview binary.

:::tip[Container shortcut]
The root `Dockerfile` builds an OCI-agnostic image containing the CLI and Web UI (Docker, Podman,
Buildah, nerdctl, or Kaniko). Build and run it without installing Rust:

```sh
podman build -t hostctl:local .    # or: docker build -t hostctl:local .
podman run --rm -p 127.0.0.1:9090:9090 -v hostctl-data:/opt/host hostctl:local
```

First boot initializes `/opt/host`; open <http://127.0.0.1:9090> and create the admin account at
`/setup` (or pass `HOSTCTL_ADMIN_USER` / `HOSTCTL_ADMIN_PASSWORD`). The rest of this guide uses the
native host binary, which is required for full host workload management (`systemd --user`,
rootless runtime, Caddy). See [Installation](/docs/getting-started/installation/#container-image-oci-agnostic).
:::

## 1. Initialize

```sh
hostctl system init --email you@example.com
hostctl system doctor
```

`system init` writes `@config/host.json`, creates the default networks (`public-web`, `database`,
`internal`), writes the base Caddyfile, and installs the socket-activated Web UI units
(`hostctl-ui.socket` / `hostctl-ui.service`). It does not install a Caddy service or check lingering;
routing expects an existing `hostctl-caddy` container. `system doctor` checks prerequisites.

## 2. Add a static site

Create the manifest at `/opt/host/@statics/site/app.json`:

```json
{
  "schemaVersion": 1,
  "name": "site",
  "type": "static",
  "enabled": true,
  "domains": ["example.com", "www.example.com"],
  "wwwRedirect": "to-apex",
  "root": ".",
  "index": "index.html",
  "spa": false,
  "compression": true
}
```

Deploy a release before expecting the site to serve content. The static compiler serves
`/srv/sites/<app>/current/<root>`; a loose `index.html` at `@statics/site/index.html` is not served
through `current`.

## 3. Deploy a static bundle

In CI (or locally), build a static bundle and deploy it as an archive or directory:

```sh
# .tar.gz, .tgz, .tar, or .zip — or a directory of built files
hostctl apps deploy site --from ./dist --tag v1
```

The bundle is extracted into an immutable release under `@statics/site/releases/`, checked for
path traversal, then promoted by atomically swapping the `current` symlink. The release id is
`<UTC timestamp>-<sanitized tag or 7 hex chars>`, for example `20261230-120000-v1`. Roll back with:

```sh
hostctl apps rollback site
```

Then reconcile routing (and reload Caddy, if the `hostctl-caddy` container is available):

```sh
hostctl system sync
```

`sync` scans and validates manifests and conflicts, rebuilds `@runtime/registry.json`, compiles and
stages routes, and attempts the Caddy validate/swap/reload pipeline. Static sites need no systemd
unit. `system sync --dry-run` only reports discovered manifest counts and does not compile routes.
`sync` does not install or start service, database, or mail units.

## 4. Run a web service

Create `/opt/host/@web-services/api/app.json`:

```json
{
  "schemaVersion": 1,
  "name": "api",
  "type": "service",
  "enabled": true,
  "domains": ["api.example.com"],
  "image": "ghcr.io/acme/api:v1",
  "internalPort": 3000,
  "networks": [
    { "name": "public-web", "alias": "api" },
    { "name": "database" }
  ],
  "health": {
    "path": "/health",
    "intervalSecs": 30,
    "timeoutSecs": 5,
    "startupTimeoutSecs": 90
  },
  "resources": { "memory": "192m", "cpus": 0.5 }
}
```

Create `deployment.env` with mode `0600` if the service needs secrets, then deploy and sync routes:

```sh
hostctl apps deploy api --tag v1
hostctl system sync
```

`apps deploy` validates the manifest, pulls the image, writes the updated `app.json`, stages and
installs `hostctl-svc-api.service` in the systemd user directory, reloads systemd, restarts the
unit, and polls the health path. If the new version does not become healthy within
`startupTimeoutSecs`, hostctl restores the previous manifest and unit and rolls back automatically
for both CLI and API deploys. The CLI's `--force` flag does not bypass the service health gate in
the preview (it is accepted for static deploy parity). `system sync` then compiles and reloads the
Caddy route for `api.example.com`.

In the preview, the CLI's `apps status`, `apps logs`, `apps start`, `apps stop`, `apps restart`, and
`apps remove` subcommands are placeholders that return `Unsupported`. Use the web UI or the units
directly:

```sh
systemctl --user status hostctl-svc-api
journalctl --user -u hostctl-svc-api -f
```

## 5. Open the web UI

The UI is socket-activated on `127.0.0.1:9090`. From your laptop, tunnel to it:

```sh
ssh -L 9090:127.0.0.1:9090 deploy@your-vps
```

Then open <http://127.0.0.1:9090>. On first run, `/setup` creates the admin account. You can also
set the password from the CLI:

```sh
hostctl ui password --username admin
```

The first request wakes `hostctl ui serve`; after 600 seconds without requests, active SSE log
streams, or mutations, it shuts down and releases its memory (target idle footprint: 0 MB).

## 6. Optional: a database

```sh
hostctl db install postgres
hostctl db create api --engine postgres --write-env
hostctl system sync
```

`db install` writes the engine manifest, generates the superuser credential file on first install,
stages and installs the engine's systemd user unit (plus its backup timer when backups are enabled),
then starts it. `db install` does not create per-app databases — run `db create` for that.

`db create --write-env` writes `DATABASE_URL` into
`@web-services/api/deployment.env` with mode `0600`. Database engines are only attached to internal
networks and never publish `5432` or `3306`. Run `hostctl system sync` to regenerate the registry
and routes.

## Next steps

- Add HTTPS routes and subpath proxies: [Routing and TLS](/docs/guides/routing-and-tls/)
- Automate deploys from CI: [CI/CD deploys](/docs/guides/ci-cd/)
- Secure public UI access: [Web UI guide](/docs/guides/web-ui/)
