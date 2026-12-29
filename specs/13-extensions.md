# SPEC-13: Declarative Extensions (Service Templates)

- **Status**: Normative
- **Schema Refs**: `schemas/extension.schema.json`, `schemas/registry.schema.json`
- **Constitution Refs**: `CONST-01`, `CONST-04`, `CONST-05`, `CONST-06`, `CONST-08`, `CONST-09`, `CONST-10`, `CONST-11`
- **ADR**: `ADR-009`

---

## 1. Design: Data-Only Extensions

- **SPEC-13.R1**: An extension is a declarative manifest at `@extensions/<name>/extension.json` validated by `extension.schema.json`. Directory `<name>` MUST equal `manifest.name`.
- **SPEC-13.R2**: Extensions MUST be data-only. They MUST NOT contain or reference executable scripts, binaries, host commands, extra runtime arguments, host mounts, environment values, or raw Caddyfile snippets. The only extension capability in v1 is `kind: "service-template"`.
- **SPEC-13.R3**: Discovery scans `@extensions/*/extension.json` (ignoring hidden directories and non-directories). Missing `extension.json` directories are ignored with a warning. Invalid extension manifests fail discovery with exit code `2` just like any other authoritative manifest.
- **SPEC-13.R4**: Extensions do not introduce a daemon, plugin loader, dynamic library, WASM runtime, or network fetch. Applying an extension materializes an ordinary `@web-services/<name>/app.json`, which then passes through the standard conflict validator, registry, unit renderer, and Caddy compiler.

---

## 2. Extension Manifest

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

- **SPEC-13.R5**: `schemaVersion` MUST be `1`. `name` follows `SPEC-01.R5`/`R6`. `version` MUST match `^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$` and be 5..=32 chars. `description` is optional (default `""`, max 512 chars). `enabled` defaults to `true`.
- **SPEC-13.R6**: `kind` MUST be `"service-template"`. `service.image` (3..=512 chars) and `service.internalPort` (`1..=65535`) are required. Defaults match `web-service.schema.json`: `protocol: "http"`, `websocket: false`, `compression: true`, `headers: {}`, `networks: ["public-web"]`, `envFile: "deployment.env"`. `service.health` and `service.resources` follow the same bounds as web services; `resources` defaults to `192m` / `0.5` CPUs when omitted.
- **SPEC-13.R7**: `service.networks` MUST be non-empty, unique, valid network names. `service.envFile` MUST be a relative filename without `..`. Header names/values follow `SPEC-01.R11`.

---

## 3. Applying Extensions & Registry

- **SPEC-13.R8**: `hostctl ext list` lists discovered extensions (`--json` returns manifests). `hostctl ext apply <extension> <name> [--domain <domain>]... [--image <image>]` resolves an enabled extension and materializes `@web-services/<name>/app.json` as a normal `type: "service"` manifest plus an empty `0600` env file when missing. Omitted `--domain` creates a private service. `--image` overrides the template image.
- **SPEC-13.R9**: `ext apply` MUST fail atomically before writing anything when: the extension is missing/disabled/invalid (`NotFound`/`ValidationError`/`ValidationError`, exit `1`/`2`/`2` respectively); `<name>` is reserved or invalid (`ValidationError` exit `2`), or already exists under `@statics`, `@web-services`, or `@infrastructure/mail` (`AlreadyExists` exit `1`); a referenced network is missing/disabled; or the resulting manifest collides on resource names or domains (`SPEC-02.R4`/`R5`/`R6`, `ValidationError` exit `2`). `--dry-run` acquires no exclusive lock, writes nothing, and reports the planned result.
- **SPEC-13.R10**: `ext apply` writes under an exclusive lock (`SPEC-02.R1`) using temp-file + `fsync` + atomic rename (`CONST-11`), writes the env file with mode `0600` (`CONST-12`), and does not start containers by itself. Operators run `hostctl sync` or deploy the service through the standard flow. Applying an extension creates a copy of the template fields in `app.json`; later edits to the extension do not retroactively alter existing services.
- **SPEC-13.R11**: `@runtime/registry.json` includes an `extensions` array with `{ name, version, kind, enabled }`, sorted by name, so the UI/API and CLI can display available templates without rescanning. Disabled extensions remain listed with `enabled: false`. `GET /api/v1/status` includes `extensions` (registry template summaries) and `mailServers` (health cards).
