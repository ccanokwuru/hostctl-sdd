# SPEC-06: Optional Global Databases & Backup/Restore Lifecycle

- **Status**: Normative
- **Schema Refs**: `schemas/database.schema.json`
- **Constitution Refs**: `CONST-01`, `CONST-12`, `CONST-13`

---

## 1. Engine Support & Resource Safeguards

- **SPEC-06.R1**: Supported engines: `postgres` (default image `docker.io/library/postgres:17-alpine`) and `mariadb` (`docker.io/library/mariadb:11.4`).
- **SPEC-06.R2**: Both engines are optional. Neither is installed unless `hostctl db install <engine>` (or Web UI Install) is triggered.
- **SPEC-06.R3 — Low-RAM Guard**: If total system RAM < `1536 MB` and one DB engine is already enabled, attempting to install/enable a second DB engine MUST emit a warning and require `--force` (CLI) or explicit modal confirmation (Web UI).
- **SPEC-06.R4 — Default Postgres Tuning**: The generated systemd unit passes `-c shared_buffers=96MB -c max_connections=20 -c work_mem=2MB -c maintenance_work_mem=32MB -c effective_cache_size=256MB -c max_wal_size=512MB` after the `postgres:17-alpine` image in `ExecStart`.
- **SPEC-06.R4a — Runtime-Agnostic Units**: Database engine units follow the native systemd shape in `SPEC-03` and invoke the configured OCI runtime (`<runtime> pull` / `<runtime> run`); when `runtime.kind == "docker"` they include `Environment=DOCKER_HOST=unix://%t/docker.sock`.
- **SPEC-06.R5 — Separate Storage**: Postgres stores data in `@data/postgres`; MariaDB stores data in `@data/mariadb`. Data directories MUST NEVER be shared.

---

## 2. Per-Application Database & Role Provisioning

`hostctl db create <app_name> --engine <postgres|mariadb> [--db <db_name>]`

- **SPEC-06.R6**: Generates a cryptographically random 32-byte hex password (`rand` / `OsRng`), creates `<app>_db` and role `<app>_user` with privileges restricted exclusively to `<app>_db` (never superuser).
- **SPEC-06.R7**: Records non-secret metadata in `@runtime/databases.json` (`engine`, `dbName`, `username`, `createdAt`).
- **SPEC-06.R8**: If `@web-services/<app>/` exists, optionally writes `DATABASE_URL` into `@web-services/<app>/deployment.env` (with `--write-env` or Web UI checkbox) using `chmod 0600`, avoiding printing plaintext passwords to stdout unless `--show-secret` is explicitly passed.

---

## 3. Backups, Retention & Safe Restore

- **SPEC-06.R9 — Logical Backups**:
  - `hostctl db backup <engine>`: runs `<runtime> exec <container> pg_dumpall` or per-DB `pg_dump` / `mariadb-dump` piped directly to gzip (`@data/backups/<engine>/<engine>-YYYYMMDD-HHMMSS.sql.gz`, mode `0600`).
  - Prunes local backups older than `backup.retentionDays` (default 7).
  - If `backup.externalHook` is configured (e.g., an executable path configured in `@config/host.json`, NOT inside app dirs), invokes it with `BACKUP_FILE` path.
- **SPEC-06.R10 — Scheduled Timer**: `hostctl db install` configures a `systemd --user` timer (`hostctl-db-backup-<engine>.timer`) running `hostctl db backup <engine>` on `backup.scheduleCron`.
- **SPEC-06.R11 — Destructive Gates (`CONST-13`)**: `hostctl db drop` and `hostctl db restore <file>` MUST require `--yes --confirm <name>` in CLI and typed confirmation in the Web UI, plus automatically take a pre-restore safety snapshot before overwriting data.
