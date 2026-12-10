# Phase 1: Manifest Models, Discovery & Derived Registry

- **Specs**: `SPEC-01`, `SPEC-02`, `SPEC-07` (`scan`, `list`)
- **Schemas**: `host.schema.json`, `static-app.schema.json`, `web-service.schema.json`, `database.schema.json`, `network.schema.json`, `registry.schema.json`
- **Entry Criteria**: Phase 0 Verification Gate passed.

## Tasks
- [ ] Implement Serde structs & custom validators matching all `schemas/*.schema.json` rules (name regex, reserved names, domain format, header injection blocklist, memory/CPU bounds).
- [ ] Implement `discovery::scanner` scanning `@networks/`, `@infrastructure/databases/`, `@statics/`, `@web-services/` (ignoring hidden dirs, never executing scripts inside app dirs per `CONST-09`).
- [ ] Implement cross-manifest conflict checker (`SPEC-02.R4..R9`: unique names, unique domains/aliases, valid network & subpath service & DB references).
- [ ] Implement `registry::builder` computing network memberships and writing `@runtime/registry.json` atomically.
- [ ] Implement `hostctl scan` and `hostctl list` (human table + `--json`).

## Verification Gate
- Unit & fixture tests validate valid/invalid manifests against `schemas/*.schema.json` parity.
- Conflict tests assert exit code `2` (`VALIDATION_ERROR`) on duplicate domain, missing network, DB on `public-web`, and header injection `{`/`}` characters.
