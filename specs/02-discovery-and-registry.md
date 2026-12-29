# SPEC-02: Discovery, Validation, Locking & Derived Registry

- **Status**: Normative
- **Schema Refs**: `schemas/registry.schema.json`
- **Constitution Refs**: `CONST-05`, `CONST-09`, `CONST-11`

---

## 1. Concurrency Locking (`flock`)

- **SPEC-02.R1**: Every mutating command (`deploy`, `rollback`, `remove`, `sync`, `network create/remove/sync`, `db install/create/drop/restore`, `routes reload`, and all mutating HTTP API endpoints) MUST acquire an exclusive advisory lock (`flock(LOCK_EX)`) on `@runtime/locks/hostctl.lock`.
- **SPEC-02.R2**: Read-only commands (`status`, `list`, `scan --dry-run`, Web UI `GET` routes) acquire `LOCK_SH` or read atomically swapped snapshots (`registry.json`) so readers never observe half-written JSON.
- **SPEC-02.R3**: CLI commands wait up to `5s` (or `--lock-timeout <secs>`) before failing with exit code `4` (`LOCK_CONTENTION`). HTTP mutation endpoints return `409 Conflict` immediately if a deploy lock is already held.

---

## 2. Discovery Algorithm

On `DiscoveryManager::scan(root)`:
1. Load and validate `@config/host.json`.
2. Scan `@networks/*.json` (ignore hidden `.` files and non-`.json` files).
3. Scan `@infrastructure/databases/*/app.json` (ignore hidden `.` dirs).
4. Scan `@statics/*/app.json` (ignore hidden `.` dirs; ignore dirs missing `app.json` and log a `WARN`).
5. Scan `@web-services/*/app.json` (ignore hidden `.` dirs; ignore dirs missing `app.json` and log a `WARN`).
6. Scan `@infrastructure/mail/*/app.json` (ignore hidden `.` dirs; ignore dirs missing `app.json` and log a `WARN`; `SPEC-12`).
7. Scan `@extensions/*/extension.json` (ignore hidden `.` dirs; ignore dirs missing `extension.json` and log a `WARN`; validate directory name equals `name`; `SPEC-13`). Extensions are templates and do not participate in resource name/domain/port conflict rules until applied as normal services.
8. **Security rule (`CONST-09`)**: Never `exec`, `source`, or evaluate any file in `@statics/*`, `@web-services/*`, or `@extensions/*`.

---

## 3. Cross-Manifest Conflict & Integrity Rules

Validation MUST fail atomically (preventing registry update, unit writes, or Caddy reload) if ANY enabled resource violates:
- **SPEC-02.R4 - Unique Resource Names**: No duplicate names within or across `@statics`, `@web-services`, and `@infrastructure/mail`.
- **SPEC-02.R5 - Unique Domains**: No domain in `domains[]` (including expanded `www.` alias when `wwwRedirect` is `"to-apex"` or `"to-www"`, plus a mail server's `hostname` and derived `mta-sts.<d>`, `autoconfig.<d>`, `autodiscover.<d>` routes for each declared mail domain) may collide across two enabled resources or with `ui.publicExposure.domain`.
- **SPEC-02.R6 - Valid Network References**: Every `networks[].name` declared by a `WebService` or `MailServer`, and every `DatabaseEngine.network`, MUST exist in `@networks/` and have `enabled: true`.
- **SPEC-02.R7 — Valid Subpath Service References**: Every `StaticApp.subpaths[].service` MUST resolve to an enabled `WebService` that has `internalPort` configured and shares at least one network with Caddy (`public-web`).
- **SPEC-02.R8 — Valid Database References**: If `WebService.database` is set, the referenced `DatabaseEngine` MUST exist and be enabled, and the service MUST declare membership in that DB engine's network (e.g., `database`).
- **SPEC-02.R9 - Host Port Uniqueness**: No two services with `publishHostPort: true` may hold the same port in `@runtime/ports.json`.
- **SPEC-02.R10 - Fixed Mail Ports**: At most one enabled mail server may exist per host because every mail server publishes fixed host ports `25`, `587`, `465`, `993` (and `4190` when ManageSieve is enabled).

---

## 4. Derived Registry (`@runtime/registry.json`)

After successful scan + validation, `hostctl` computes membership lists, current static release targets, and image digests, then writes `@runtime/registry.json` via temp-file + `fsync` + atomic `rename`:

```json
{
  "schemaVersion": 1,
  "generatedAt": "2026-12-10T15:00:00Z",
  "networks": {
    "public-web": { "internal": false, "members": ["caddy", "api"] },
    "database": { "internal": true, "members": ["postgres", "api"] }
  },
  "statics": [
    {
      "name": "app",
      "domains": ["app.example.com"],
      "currentRelease": "20261210-150000-a1b2c3d",
      "enabled": true
    }
  ],
  "services": [
    {
      "name": "api",
      "domains": ["api.example.com"],
      "image": "ghcr.io/yourname/project-api:production",
      "networks": ["public-web", "database", "internal"],
      "hostPort": null,
      "enabled": true
    }
  ],
  "databases": [
    {
      "engine": "postgres",
      "enabled": true,
      "network": "database",
      "provisionedDbs": ["api_db"]
    }
  ],
  "mailServers": [
    {
      "name": "mail",
      "engine": "uwumail",
      "hostname": "mail.example.com",
      "domains": ["example.com"],
      "image": "ghcr.io/minifyx/uwumail-server:latest",
      "networks": ["public-web"],
      "proxyPort": 8080,
      "enabled": true
    }
  ],
  "extensions": [
    {
      "name": "uptime-kuma",
      "version": "1.0.0",
      "kind": "service-template",
      "enabled": true
    }
  ]
}
```
