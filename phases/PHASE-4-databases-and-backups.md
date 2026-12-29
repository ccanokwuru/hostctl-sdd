# Phase 4: Optional Global Databases & Backup/Restore Lifecycle

- **Specs**: `SPEC-06`, `SPEC-07` (`db *`)
- **Schemas**: `database.schema.json`
- **ADRs**: `ADR-006`
- **Entry Criteria**: Phase 3 Verification Gate passed.

## Tasks
- [ ] Implement `database::postgres` and `database::mariadb` native systemd unit templates (internal `database` network only, bind/volume storage under `@data/`, conservative 1 GB RAM tuning).
- [ ] Implement `hostctl db install <engine>` with low-RAM second-engine guard (`SPEC-06.R3`) and superuser `deployment.env` (`0600`) generation.
- [ ] Implement `hostctl db create <app> --engine <engine>` (least-privilege role + isolated DB + `@runtime/databases.json` + optional `--write-env` into `@web-services/<app>/deployment.env`).
- [ ] Implement `hostctl db list` and `hostctl db connection <app>` (masked by default, `--show-secret` opt-in).
- [ ] Implement `hostctl db backup <engine>` (compressed `.sql.gz`, retention pruning, `externalHook` invocation) and `systemd --user` backup timer installation.
- [ ] Implement `hostctl db restore` and `hostctl db drop` with mandatory `--yes --confirm <name>` gate (`CONST-13`, exit code `8`) and pre-restore safety snapshot.

## Verification Gate
- Unit tests verify confirmation gate (exit `8`), secret masking by default, and rejection of `public-web` network on DB manifests.
- Linux OCI runtime test (Podman or Docker) installs `postgres:17-alpine`, creates `api_db` + `api_user`, verifies connection from a test container on `database` network, runs backup + restore, and verifies data integrity.
