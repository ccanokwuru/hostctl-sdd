---
title: Manifest schemas
description: Field-by-field reference for every JSON manifest, host configuration, registry, and port allocation file under HOSTCTL_ROOT.
---

hostctl reads authoritative JSON manifests from fixed paths under `HOSTCTL_ROOT` (default
`/opt/host`). Rust `serde` structs and validators stay 1:1 aligned with the JSON Schemas in
`schemas/*.schema.json`.

## Common rules

- All manifests are JSON objects with `"schemaVersion": 1` and **no additional properties**
  (`additionalProperties: false`). Unknown fields fail validation (exit `2`).
- The directory/file name must match `name` where the manifest has one (`@statics/<name>`,
  `@web-services/<name>`, `@networks/<name>.json`, `@infrastructure/databases/<engine>`,
  `@infrastructure/mail/<name>`, `@extensions/<name>`).
- Resource names must be unique across statics, services, and mail servers; collisions fail
  discovery when at least one colliding resource is enabled.
- Domains use the pattern
  `^(\*\.)?[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?)+$`
  (mail hostname/domains are non-wildcard). Domains must be unique across enabled static apps,
  services, and mail hostnames/derived names.
- Header objects use names matching `^[A-Za-z0-9-]+$` and values without CR/LF, `{`, `}`, or `;`
  (max 512 chars).
- Static site directories live at `@statics/<name>/`; web services at `@web-services/<name>/`;
  manifests are `app.json` in both. `deployment.env` is the default env file, written `0600`.
- Hostctl never executes scripts or binaries from `@statics/*` or `@web-services/*`.

Manifest location summary:

| Manifest | Path | Schema file |
| :--- | :--- | :--- |
| Host config | `@config/host.json` | `schemas/host.schema.json` |
| Static app | `@statics/<name>/app.json` | `schemas/static-app.schema.json` |
| Web service | `@web-services/<name>/app.json` | `schemas/web-service.schema.json` |
| Network | `@networks/<name>.json` | `schemas/network.schema.json` |
| Database engine | `@infrastructure/databases/<engine>/app.json` | `schemas/database.schema.json` |
| Mail server | `@infrastructure/mail/<name>/app.json` | `schemas/mail-server.schema.json` |
| Extension | `@extensions/<name>/extension.json` | `schemas/extension.schema.json` |
| Derived registry | `@runtime/registry.json` | `schemas/registry.schema.json` |
| Optional port allocations | `@runtime/ports.json` | `schemas/ports.schema.json` |

## Static app manifest

Path: `@statics/<name>/app.json`. Also see [Static sites](/docs/guides/static-sites/).

```json
{
  "schemaVersion": 1,
  "name": "marketing",
  "type": "static",
  "enabled": true,
  "domains": ["example.com", "www.example.com"],
  "wwwRedirect": "to-apex",
  "root": ".",
  "index": "index.html",
  "spa": false,
  "compression": true,
  "headers": { "X-Content-Type-Options": "nosniff" },
  "subpaths": [
    { "path": "/api", "service": "api", "stripPrefix": true, "websocket": true }
  ]
}
```

| Field | Required | Default | Constraints |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `^[a-z][a-z0-9-]{0,39}$`; reserved: `caddy`, `hostctl`, `hostctl-ui`, `localhost`, `all` |
| `type` | yes | — | `"static"` |
| `enabled` | yes | — | Boolean |
| `domains` | yes | — | Array, min 1, unique, valid domain patterns |
| `wwwRedirect` | no | `"none"` | `"none"`, `"to-apex"`, `"to-www"` |
| `root` | no | `"."` | Relative path segments (`[a-zA-Z0-9._-]+`) or `.`; must stay inside the release |
| `index` | no | `"index.html"` | `[a-zA-Z0-9._-]+` |
| `spa` | no | `false` | SPA fallback handling |
| `compression` | no | `true` | Enable response compression in Caddy |
| `headers` | no | `{}` | Response header map; no CR/LF/`{}`/`;` in values |
| `subpaths` | no | `[]` | Array of `{path, service, stripPrefix=false, websocket=false}` |

Subpath rules: `path` matches `^/[a-zA-Z0-9/_*.-]+$`; `service` must reference an enabled web
service with an `internalPort` that joins `public-web`; subpaths are compiled longest-prefix first.

## Web service manifest

Path: `@web-services/<name>/app.json`. Also see [Web services](/docs/guides/web-services/).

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
  "headers": {},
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

| Field | Required | Default | Constraints |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `^[a-z][a-z0-9-]{0,39}$`; same reserved names as static |
| `type` | yes | — | `"service"` |
| `enabled` | yes | — | Boolean; disabled services are discovered but excluded from routing |
| `domains` | no | `[]` | Unique valid domains; a service with public domains must join `public-web` |
| `image` | yes | — | 3–512 chars |
| `internalPort` | yes | — | 1–65535 |
| `protocol` | no | `"http"` | Only `"http"` |
| `websocket` | no | `false` | |
| `compression` | no | `true` | |
| `headers` | no | `{}` | Same header rules |
| `networks` | yes | — | Min 1; objects `{name, alias?}`; valid networks, must exist and be enabled; alias defaults to the service name |
| `database` | no | `null` | `{engine: postgres\|mariadb, name: ^[a-z][a-z0-9_]{0,62}$}`; engine must be installed/enabled and the service must join that engine's network |
| `health` | no | `null` | If set, `path` required (`^/[a-zA-Z0-9/_.-]*$`); `intervalSecs` 5–300 default 30; `timeoutSecs` 1–60 default 5; `startupTimeoutSecs` 10–600 default 90 |
| `resources.memory` | no | `192m` | `^[1-9][0-9]*[mg]$` |
| `resources.cpus` | no | `0.5` | 0.05–4.0 |
| `publishHostPort` | no | `false` | Publishes the internal port on the host when true (allocated port table; CLI allocator is a preview stub) |
| `publishBind` | no | `"127.0.0.1"` | `"127.0.0.1"` or `"0.0.0.0"` |
| `envFile` | no | `"deployment.env"` | `[a-zA-Z0-9._-]+`, relative, no `..` |

## Network manifest

Path: `@networks/<name>.json`. Also see [Networks](/docs/guides/networks/).

| Field | Required | Default | Constraints |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `^[a-z][a-z0-9-]{0,31}$`; equals file stem |
| `driver` | yes | — | Only `"bridge"` |
| `internal` | yes | — | Boolean |
| `enabled` | yes | — | Boolean |

## Database engine manifest

Path: `@infrastructure/databases/<engine>/app.json`. Also see
[Databases and backups](/docs/guides/databases/).

| Field | Required | Default | Constraints |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `postgres` or `mariadb` |
| `type` | yes | — | `"database"` |
| `engine` | yes | — | `postgres` or `mariadb` |
| `version` | yes | `17` / `11.4` | 1–32 chars |
| `image` | yes | `docker.io/library/postgres:17-alpine` / `docker.io/library/mariadb:11.4` | 3–512 chars |
| `enabled` | yes | — | Boolean |
| `port` | yes | `5432` / `3306` | Must be the engine's fixed port |
| `network` | yes | `database` | Valid network name, never `"public-web"` |
| `storage.driver` | yes | `bind` | `"bind"` or `"volume"` |
| `storage.hostPath` | yes | `@data/postgres` / `@data/mariadb` | Non-empty |
| `storage.mount` | yes | `/var/lib/postgresql/data` / `/var/lib/mysql` | Must start with `/` |
| `resources.memory` | no | `256m` | `^[1-9][0-9]*[mg]$` |
| `resources.cpus` | no | `0.4` | 0.1–4.0 |
| `settings.sharedBuffers` | no | `96MB` | `^[1-9][0-9]*(MB\|GB)$` |
| `settings.maxConnections` | no | `20` | 5–500 |
| `settings.workMem` | no | `2MB` | `^[1-9][0-9]*(KB\|MB)$` |
| `settings.maintenanceWorkMem` | no | `32MB` | `^[1-9][0-9]*(MB\|GB)$` |
| `backup.enabled` | yes (inside `backup`) | `true` | Boolean |
| `backup.scheduleCron` | no | `0 2 * * *` | Five-field cron |
| `backup.retentionDays` | yes (inside `backup`) | `7` | 1–365 |
| `backup.externalHook` | no | `null` | Absolute path to an executable outside `@statics`/`@web-services` |

The `backup` object is optional in the manifest; when omitted, the defaults above apply.
Host-level `backup` fields in `@config/host.json` override the manifest values when set.

## Mail server manifest

Path: `@infrastructure/mail/<name>/app.json`. Also see [Mail server](/docs/guides/mail-server/).

| Field | Required | Default | Constraints |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `^[a-z][a-z0-9-]{0,39}$`; reserved names rejected |
| `type` | yes | — | `"mail"` |
| `engine` | yes | — | Only `"uwumail"` |
| `hostname` | yes | — | Non-wildcard FQDN; must not appear in `domains` |
| `domains` | yes | — | Min 1 unique non-wildcard FQDNs |
| `enabled` | yes | — | Boolean; at most one enabled mail server per host |
| `image` | no | `ghcr.io/minifyx/uwumail-server:latest` | 3–512 chars |
| `proxyPort` | no | `8080` | 1–65535, not `25`/`465`/`587`/`993`/`4190` |
| `networks` | no | `["public-web"]` | Min 1 unique valid network names |
| `resources.memory` | no | `512m` | `^[1-9][0-9]*[mg]$` |
| `resources.cpus` | no | `0.5` | 0.05–4.0 |
| `managesieve` | no | `true` | Boolean |
| `tlsMode` | no | `"acme"` | `"acme"` or `"self-signed"` |
| `trustedProxies` | no | `[]` | Unique IP/CIDR strings (no hostnames), 2–64 chars |
| `envFile` | no | `"deployment.env"` | `[a-zA-Z0-9._-]+`, no `..` |

## Extension manifest

Path: `@extensions/<name>/extension.json`. Also see [Extensions](/docs/guides/extensions/).

| Field | Required | Default | Constraints |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `^[a-z][a-z0-9-]{0,39}$`; reserved names rejected |
| `version` | yes | — | `^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$`, 5–32 chars |
| `description` | no | `""` | Max 512 chars |
| `enabled` | no | `true` | Boolean |
| `kind` | yes | — | Only `"service-template"` |
| `service.image` | yes | — | 3–512 chars |
| `service.internalPort` | yes | — | 1–65535 |
| `service.protocol` | no | `"http"` | Only `"http"` |
| `service.websocket` | no | `false` | Boolean |
| `service.compression` | no | `true` | Boolean |
| `service.headers` | no | `{}` | Same header rules |
| `service.networks` | no | `["public-web"]` | Min 1 unique valid network names |
| `service.health` | no | `null` | Same shape/bounds as web service health |
| `service.resources.memory` | no | `192m` | Pattern |
| `service.resources.cpus` | no | `0.5` | 0.05–4.0 |
| `service.envFile` | no | `"deployment.env"` | `[a-zA-Z0-9._-]+`, no `..` |

## Host configuration

Path: `@config/host.json`. Created by `system init` and editable from the Web UI settings page.

| Field | Required | Default | Constraints |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `acmeEmail` | yes | — | Email format, 3–254 chars |
| `acmeStaging` | no | `false` | Boolean |
| `caddyImage` | no | `docker.io/library/caddy:2-alpine` | Non-empty |
| `caddyMemoryLimit` | no | `64m` | `^[1-9][0-9]*[mg]$` |
| `runtime.kind` | no | `"podman"` | `"podman"` or `"docker"` |
| `runtime.binary` | no | `null` | `[A-Za-z0-9_./-]+` |
| `releaseRetention` | no | `5` | 1–50 |
| `staticRetention` | no | `5` | 1–50 |
| `maxUploadMb` | no | `50` | 1–512 |
| `backup.enabled` | no | — | Boolean; overrides manifest when set |
| `backup.scheduleCron` | no | — | String |
| `backup.retentionDays` | no | — | 1–365 |
| `backup.externalHook` | no | — | String or null |
| `setup.panelUrl` | no | `""` | `https?://...` or empty, max 512 |
| `setup.deployToken` | no | `""` | `hctl_...` pattern or empty, max 512 |
| `setup.sshHost` | no | `""` | Non-whitespace, max 255 |
| `setup.sshUser` | no | `"deploy"` | Unix username pattern or empty, max 32 |
| `setup.sshKey` | no | `""` | Max 16384 |
| `setup.hostctlUser` | no | `"deploy"` | Unix username pattern or empty, max 32 |
| `setup.hostctlRoot` | no | `"/opt/host"` | Absolute path pattern, max 255 |
| `setup.version` | no | `"latest"` | `[A-Za-z0-9._+-]*`, max 64 |
| `setup.rustLog` | no | `"hostctl=info"` | No CR/LF, max 256 |
| `ui.enabled` | yes | `true` | Boolean |
| `ui.listen` | yes | `"127.0.0.1:9090"` | Pattern `^127\.0\.0\.1:[1-9][0-9]{0,4}$` |
| `ui.idleTimeoutSecs` | no | `600` | 0–86400 (`0` disables auto-shutdown) |
| `ui.sessionTtlSecs` | no | `43200` | 300–604800 |
| `ui.publicExposure.enabled` | yes (inside `publicExposure`) | `false` | Boolean |
| `ui.publicExposure.domain` | no | `null` | FQDN pattern |
| `ui.publicExposure.allowedCidrs` | no | `[]` | Array of 3–64 char strings |

## Derived registry

Path: `@runtime/registry.json` (required fields all present; `additionalProperties: false` at each
level). Written by `apps scan`, `system sync`, deploys, and UI staging syncs.

| Field | Type | Description |
| :--- | :--- | :--- |
| `schemaVersion` | integer | `1` |
| `generatedAt` | string (date-time) | Generation timestamp |
| `networks` | object name → `{internal, members[]}` | Network summary and attached members |
| `statics` | array of `{name, domains[], currentRelease, enabled}` | `currentRelease` is string or null |
| `services` | array of `{name, domains[], image, networks[], hostPort, enabled}` | `hostPort` is integer or null |
| `databases` | array of `{engine, enabled, network, provisionedDbs[]}` | Engines installed |
| `mailServers` | array of `{name, engine, hostname, domains[], image, networks[], proxyPort, enabled}` | Mail servers |
| `extensions` | array of `{name, version, kind, enabled}` | Extension templates, sorted by name |

## Optional port allocations

Path: `@runtime/ports.json`. Optional; read by conflict validation when present. The allocator
CLI commands are stubs in the preview.

| Field | Required | Constraints |
| :--- | :---: | :--- |
| `schemaVersion` | yes | `1` |
| `rangeStart`, `rangeEnd` | yes | Integers 1024–65535 |
| `reserved` | yes | Unique integers 1–65535 |
| `allocations` | yes | Object mapping service names (`^[a-z][a-z0-9-]{0,39}$`) to ports 1024–65535 |

## Runtime state files

Beyond the schemas above, hostctl reads/writes these runtime state files:

- `@runtime/locks/hostctl.lock` — `flock` lock file for mutations.
- `@runtime/databases.json` — provisioned app database metadata (`db create`/`db drop`).
- `@config/auth/users.json`, `session.key`, `tokens.json` — auth secrets, all `0600`.
- `@web-services/<name>/releases.json` — service deploy/rollback history (array of
  `{tag_or_digest, deployed_at, status}` entries, capped by `releaseRetention`).
- `@statics/<name>/releases/<id>/` plus `current` symlink (or `.hostctl-current` marker on
  Windows) — static release layout.
- `@config/generated/routes.caddy`, `routes.caddy.tmp`, `routes.caddy.bak` — compiled/staged/backup
  Caddy routes.
