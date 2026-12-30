---
title: Extensions
description: Use data-only service templates under @extensions to materialize standard web services with one command.
---

Extensions are declarative **data-only service templates** stored under
`@extensions/<name>/extension.json`. They cannot supply commands, scripts, mounts, environment
values, or raw Caddyfile snippets. Applying an extension copies its fields into an ordinary
`@web-services/<name>/app.json` manifest, which then goes through the normal validation, registry,
unit rendering, and routing pipeline.

## Preview status

`ext list` and `ext apply` work in the v0.1 preview. Applying an extension only materializes files;
it does not render/install a unit, start a container, or reload Caddy.

## Manifest

`/opt/host/@extensions/uptime-kuma/extension.json`:

```json
{
  "schemaVersion": 1,
  "name": "uptime-kuma",
  "version": "1.0.0",
  "description": "Uptime Kuma monitoring service template",
  "enabled": true,
  "kind": "service-template",
  "service": {
    "image": "docker.io/louislam/uptime-kuma:1",
    "internalPort": 3001,
    "protocol": "http",
    "websocket": true,
    "compression": true,
    "headers": {},
    "networks": ["public-web"],
    "health": {
      "path": "/",
      "intervalSecs": 30,
      "timeoutSecs": 5,
      "startupTimeoutSecs": 90
    },
    "resources": { "memory": "192m", "cpus": 0.5 },
    "envFile": "deployment.env"
  }
}
```

| Field | Required | Default | Notes |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `^[a-z][a-z0-9-]{0,39}$`; reserved names `caddy`, `hostctl`, `hostctl-ui`, `localhost`, `all` rejected; must match directory name |
| `version` | yes | — | `^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$`, 5–32 chars |
| `description` | no | `""` | Max 512 chars |
| `enabled` | no | `true` | Disabled extensions remain listed but cannot be applied |
| `kind` | yes | — | Only `"service-template"` |
| `service.image` | yes | — | OCI image reference, 3–512 chars |
| `service.internalPort` | yes | — | 1–65535 |
| `service.protocol` | no | `"http"` | Only `"http"` |
| `service.websocket` | no | `false` | |
| `service.compression` | no | `true` | |
| `service.headers` | no | `{}` | Header name `[A-Za-z0-9-]+`; value max 512 chars without CR/LF/`{}`/`;` |
| `service.networks` | no | `["public-web"]` | Non-empty, unique valid network names |
| `service.health` | no | `null` | If set, `path` required (`^/[a-zA-Z0-9/_.-]*$`); `intervalSecs` 5–300 default 30; `timeoutSecs` 1–60 default 5; `startupTimeoutSecs` 10–600 default 90 |
| `service.resources` | no | `192m` / `0.5` | Memory pattern `[1-9][0-9]*[mg]`; cpus 0.05–4.0 |
| `service.envFile` | no | `"deployment.env"` | Relative filename without `..` |

## Listing extensions

```bash
hostctl ext list
hostctl ext list --json
```

The table has columns `NAME VERSION ENABLED KIND DESCRIPTION`. If none are found it prints:

```text
No extensions found under @extensions/.
```

`--json` returns the discovered extension manifests. Invalid extension manifests fail discovery
with exit `2`, just like other authoritative manifests.

## Applying an extension

```bash
hostctl ext apply uptime-kuma status
hostctl ext apply uptime-kuma status --domain status.example.com
hostctl ext apply uptime-kuma status --image docker.io/louislam/uptime-kuma:1.23.16 --domain status.example.com
```

`ext apply <EXTENSION> <NAME>`:

- Resolves an enabled extension and builds a normal `type: "service"` manifest named `<NAME>`.
- `--domain` is repeatable; omitting it creates a private service with no public route.
- `--image` overrides the template image.
- Writes `@web-services/<name>/app.json` atomically and creates an empty `0600` env file
  (`deployment.env` by default) if it does not already exist.
- Creates no unit and starts no container. The command prints:

  ```text
  Created web service 'status' from extension 'uptime-kuma' (1.0.0) at /opt/host/@web-services/status/app.json
  Next: run `hostctl sync` to reconcile the registry, units, and routes.
  ```

  The `hostctl sync` hint is stale in the preview; use `hostctl system sync` (or the grouped
  commands) as described in [Quick start](/docs/getting-started/quick-start/).

- `--dry-run` takes no exclusive lock, writes nothing, and reports the planned result.
- `--json` returns `{extension, version, name, image, internalPort, domains, manifestPath, envPath, dryRun}`.

### Validation and atomicity

All checks run before the first write. `ext apply` fails without creating files when:

- The extension is missing (`NotFound`, exit `1`), disabled (`ValidationError`, exit `2`), or invalid
  (`ValidationError`, exit `2`).
- `<NAME>` is invalid or reserved (`ValidationError`, exit `2`).
- `<NAME>` already exists under `@statics`, `@web-services`, or `@infrastructure/mail`
  (`AlreadyExists`, exit `1`).
- A referenced network is missing or disabled, or the resulting manifest collides on unique
  resource names, domains, or other cross-manifest rules (`ValidationError`, exit `2`).

Applying copies the template fields at that moment; later edits to the extension do not
retroactively change existing services. The materialized service is independent and can be edited
like any other web service manifest.

## Next steps after apply

`ext apply` only creates the manifest and env file. To run the service:

1. Edit `@web-services/<name>/deployment.env` (mode `0600`) if the image needs environment values.
2. Validate/register and stage routes with `hostctl system sync`, or deploy the service with
   `hostctl apps deploy <name>` so its systemd unit is rendered, installed, and health-checked.
3. If you added `--domain`, complete the Caddy step (`system sync` or `routes reload` in the UI)
   and make sure DNS points at the host. See [Web services](/docs/guides/web-services/) and
   [Routing and TLS](/docs/guides/routing-and-tls/).

## Registry and API

The discovery registry (`@runtime/registry.json`) records extensions as
`{ name, version, kind, enabled }` sorted by name, including disabled ones. `GET /api/v1/status`
includes the same summaries plus `mailServers` health cards, and the dashboard displays discovered
extensions from the registry.
