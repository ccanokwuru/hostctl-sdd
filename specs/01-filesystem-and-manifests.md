# SPEC-01: Filesystem Layout & Manifest Contracts

- **Status**: Normative
- **Schema Refs**: `schemas/host.schema.json`, `schemas/static-app.schema.json`, `schemas/web-service.schema.json`, `schemas/database.schema.json`, `schemas/mail-server.schema.json`, `schemas/extension.schema.json`, `schemas/network.schema.json`
- **Constitution Refs**: `CONST-05`, `CONST-08`, `CONST-09`, `CONST-11`

---

## 1. Root Resolution (`HOSTCTL_ROOT`)

- **SPEC-01.R1**: `hostctl` resolves `HOSTCTL_ROOT` in priority order:
  1. CLI flag `--root <path>`
  2. Environment variable `HOSTCTL_ROOT`
  3. Default `/opt/host`
- **SPEC-01.R2**: All relative paths inside manifests MUST resolve within their owning app directory (reject `..` traversal or symlinks escaping `HOSTCTL_ROOT`).

---

## 2. Global Configuration (`@config/host.json`)

```json
{
  "schemaVersion": 1,
  "acmeEmail": "admin@example.com",
  "acmeStaging": false,
  "caddyImage": "docker.io/library/caddy:2-alpine",
  "caddyMemoryLimit": "64m",
  "runtime": {
    "kind": "podman",
    "binary": null
  },
  "releaseRetention": 5,
  "staticRetention": 5,
  "ui": {
    "enabled": true,
    "listen": "127.0.0.1:9090",
    "idleTimeoutSecs": 600,
    "publicExposure": {
      "enabled": false,
      "domain": "panel.example.com",
      "allowedCidrs": []
    }
  }
}
```

- **SPEC-01.R3**: `acmeEmail` MUST be a valid email address; `releaseRetention` and `staticRetention` MUST be integers in `1..=50`.
- **SPEC-01.R4**: `ui.listen` MUST bind to `127.0.0.1:<port>` unless `ui.publicExposure.enabled` is handled through Caddy (never bind `axum` directly to `0.0.0.0`).
- **SPEC-01.R4a — OCI Runtime Selection**: `runtime.kind` MUST be `"podman"` (default when omitted) or `"docker"`; `runtime.binary` is an optional safe CLI path/name override (defaults to the canonical binary for `kind`) and MUST reject whitespace and shell metacharacters. One runtime kind applies to the whole host (`ADR-007`).

---

## 3. Naming Rules (All Manifests)

- **SPEC-01.R5**: Resource `name` MUST match `^[a-z][a-z0-9-]{0,39}$` (lowercase DNS/systemd-safe slug, max 40 chars).
- **SPEC-01.R6**: Reserved names `caddy`, `hostctl`, `hostctl-ui`, `localhost`, `all` MUST be rejected for user apps/services.
- **SPEC-01.R7**: Every directory name under `@statics/<dir>` or `@web-services/<dir>` MUST equal `manifest.name`.

---

## 4. Static App Manifest (`@statics/<name>/app.json`)

```json
{
  "schemaVersion": 1,
  "name": "app",
  "type": "static",
  "enabled": true,
  "domains": ["app.example.com", "www.app.example.com"],
  "wwwRedirect": "to-apex",
  "root": ".",
  "index": "index.html",
  "spa": true,
  "compression": true,
  "headers": {
    "X-Frame-Options": "SAMEORIGIN",
    "Referrer-Policy": "strict-origin-when-cross-origin"
  },
  "subpaths": [
    {
      "path": "/api/*",
      "service": "api",
      "stripPrefix": false,
      "websocket": true
    }
  ]
}
```

- **SPEC-01.R8**: `domains` MUST contain at least 1 valid FQDN/hostname (no schemes, ports, or wildcards unless `*.domain` explicitly valid).
- **SPEC-01.R9**: `wwwRedirect` enum: `"none"` (default), `"to-apex"`, `"to-www"`.
- **SPEC-01.R10**: `root` MUST be a relative subdirectory inside the deployed `current` release (default `"."`, normalized without leading `/` or `..`).
- **SPEC-01.R11**: `headers` keys and values MUST pass strict character validation (no newlines, braces `{` `}`, semicolons, or Caddy placeholder injection).
- **SPEC-01.R12**: `subpaths[].service` MUST reference an existing enabled `WebService` name.

---

## 5. Web Service Manifest (`@web-services/<name>/app.json`)

```json
{
  "schemaVersion": 1,
  "name": "api",
  "type": "service",
  "enabled": true,
  "domains": ["api.example.com"],
  "image": "ghcr.io/yourname/project-api:production",
  "internalPort": 3000,
  "protocol": "http",
  "websocket": true,
  "compression": true,
  "networks": [
    { "name": "public-web", "alias": "api" },
    { "name": "database" },
    { "name": "internal" }
  ],
  "database": {
    "engine": "postgres",
    "name": "api_db"
  },
  "health": {
    "path": "/health",
    "intervalSecs": 30,
    "timeoutSecs": 5,
    "startupTimeoutSecs": 90
  },
  "resources": {
    "memory": "192m",
    "cpus": 0.5
  },
  "publishHostPort": false,
  "envFile": "deployment.env"
}
```

- **SPEC-01.R13**: `domains` MAY be empty `[]` ONLY for private internal/worker services (in which case no Caddy route is emitted and `public-web` network is optional).
- **SPEC-01.R14**: `internalPort` MUST be `1..=65535`.
- **SPEC-01.R15**: `resources.memory` MUST match `^[1-9][0-9]*[mg]$` (megabytes or gigabytes); `resources.cpus` MUST be `0.05..=4.0`.
- **SPEC-01.R16**: `publishHostPort` defaults to `false`. When `true`, `NetworkingManager` assigns a port in `31000..=31999` bound to `127.0.0.1` by default unless `publishBind` is `"0.0.0.0"`.
- **SPEC-01.R17**: `envFile` defaults to `"deployment.env"` relative to `@web-services/<name>/` and MUST exist (or be created empty with `0600` perms) before container start.

---

## 6. Database Engine Manifest (`@infrastructure/databases/<engine>/app.json`)

```json
{
  "schemaVersion": 1,
  "name": "postgres",
  "type": "database",
  "engine": "postgres",
  "version": "17",
  "image": "docker.io/library/postgres:17-alpine",
  "enabled": true,
  "port": 5432,
  "network": "database",
  "storage": {
    "driver": "bind",
    "hostPath": "@data/postgres",
    "mount": "/var/lib/postgresql/data"
  },
  "resources": {
    "memory": "256m",
    "cpus": 0.4
  },
  "settings": {
    "sharedBuffers": "96MB",
    "maxConnections": 20,
    "workMem": "2MB",
    "maintenanceWorkMem": "32MB"
  },
  "backup": {
    "enabled": true,
    "scheduleCron": "0 2 * * *",
    "retentionDays": 7,
    "externalHook": null
  }
}
```

- **SPEC-01.R18**: Supported `engine` values are `"postgres"` and `"mariadb"`.
- **SPEC-01.R19**: `network` MUST be an internal network (`internal: true`, default `"database"`). Attaching a database engine to `"public-web"` MUST be rejected (`CONST-12`).

### 6a. Mail Server Manifest (`@infrastructure/mail/<name>/app.json`)

Defined in `SPEC-12`: `type: "mail"`, `engine: "uwumail"`, required `hostname` and non-empty `domains`, optional `image`, `proxyPort` (default `8080`), `networks` (default `["public-web"]`), `resources` (default `512m` / `0.5` CPUs), `managesieve` (default `true`), `tlsMode` (`acme` default / `self-signed`), `trustedProxies` (default `[]`), and `envFile` (default `deployment.env`). Rendered `config.toml` and `deployment.env` live beside the manifest; persistent SQLite state lives under `@data/mail/<name>/`.

### 6b. Declarative Extension Manifest (`@extensions/<name>/extension.json`)

Defined in `SPEC-13`: data-only service templates with `kind: "service-template"`. Extensions cannot express commands, mounts, scripts, environment values, or raw Caddy directives; `hostctl ext apply` materializes an ordinary `@web-services/<name>/app.json`. Extension directory names MUST equal `manifest.name`.

---

## 7. Named Network Manifest (`@networks/<name>.json`)

```json
{
  "schemaVersion": 1,
  "name": "database",
  "driver": "bridge",
  "internal": true,
  "enabled": true
}
```

- **SPEC-01.R20**: Network manifests declare topology properties (`name`, `driver`, `internal`, `enabled`). Membership is **never** stored manually inside `@networks/*.json`; it is computed dynamically from `WebService` and `DatabaseEngine` manifests (`SPEC-02`).
