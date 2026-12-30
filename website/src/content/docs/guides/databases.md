---
title: Databases and backups
description: Install one shared PostgreSQL or MariaDB engine, provision scoped app databases, and run compressed backups, restores, and drops.
---

`hostctl` manages up to one shared PostgreSQL engine and one shared MariaDB engine on the host,
provisions isolated databases and least-privilege roles per app, and runs compressed backups with
retention and scheduled timers. Databases are optional; nothing is installed until you run
`hostctl db install`.

## Manifest

Installing an engine writes `/opt/host/@infrastructure/databases/<engine>/app.json`:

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
  "resources": { "memory": "256m", "cpus": 0.4 },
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

| Field | Required | Default | Notes |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `postgres` or `mariadb`; must match directory name |
| `type` | yes | — | `"database"` |
| `engine` | yes | — | `postgres` or `mariadb` |
| `version` | yes | `17` / `11.4` | 1–32 chars |
| `image` | yes | `docker.io/library/postgres:17-alpine` / `docker.io/library/mariadb:11.4` | OCI image reference |
| `enabled` | yes | — | Set to `true` by install |
| `port` | yes | `5432` / `3306` | Fixed per engine |
| `network` | yes | `database` | Must be an existing enabled network and never `public-web` |
| `storage.driver` | yes | `bind` | `bind` or `volume` |
| `storage.hostPath` | yes | `@data/postgres` / `@data/mariadb` | Root-relative path |
| `storage.mount` | yes | `/var/lib/postgresql/data` / `/var/lib/mysql` | Absolute container mount path |
| `resources.memory` | no | `256m` | Pattern `[1-9][0-9]*[mg]` |
| `resources.cpus` | no | `0.4` | 0.1–4.0 |
| `settings.*` | no | see above | PostgreSQL tuning values; defaults shown in the example |
| `backup.enabled` | yes (inside `backup`) | `true` | Enables the backup timer on install |
| `backup.scheduleCron` | no | `0 2 * * *` | Standard five-field cron expression |
| `backup.enabled` note | — | — | Host-level `backup` settings in `@config/host.json`, when set, override the manifest values at install/backup time |
| `backup.retentionDays` | yes (inside `backup`) | `7` | 1–365 days |
| `backup.externalHook` | no | `null` | Absolute executable path outside `@statics` and `@web-services` |

## Installing an engine

```bash
hostctl db install postgres
hostctl db install mariadb --force
```

What `db install` does:

1. **Low-RAM second-engine guard** — if another engine is already installed and total host RAM is
   below 1536 MB, install fails unless `--force` is passed. This is the only check performed.
2. Loads the existing manifest (if any) and preserves its data/backup settings; it enables the
   engine again but does not rotate an existing superuser password.
3. Validates the manifest and ensures the referenced network manifest exists and is internal. If
   the network manifest is missing, `db install` creates it with `driver: "bridge"` and
   `internal: true`; an existing non-internal network is rejected.
4. Pulls the image with the configured runtime **before** writing files.
5. Writes the manifest, the superuser env file
   `@infrastructure/databases/<engine>/deployment.env` (a 64-character generated password is only
   created on first install), and the data directory.
6. Stages the network unit `hostctl-net-<network>.service` under `@units/networks/` and the engine
   unit `hostctl-db-<engine>.service` under `@units/services/`, installs both into the systemd
   user directory, runs `daemon-reload`, and starts the engine unit.
7. When `backup.enabled` resolves to true, writes the backup timer/service to `@units/timers/` and
   the systemd user directory and enables `hostctl-db-backup-<engine>.timer`.

`--dry-run` performs no writes and no runtime calls. `--json` returns the install result object.

### Engine unit

The rendered unit runs the configured OCI runtime directly with explicit arguments:

```ini
# Managed by hostctl - DO NOT EDIT
# hostctl-sha256: <hash>
[Unit]
Description=hostctl database engine postgres
Wants=hostctl-net-database.service
After=hostctl-net-database.service

[Service]
ExecStartPre=podman pull docker.io/library/postgres:17-alpine
ExecStart=podman run --name hostctl-db-postgres --network hostctl-net-database \
  --network-alias postgres \
  --env-file /opt/host/@infrastructure/databases/postgres/deployment.env \
  -v /opt/host/@data/postgres:/var/lib/postgresql/data:Z --memory 256m --cpus 0.4 \
  docker.io/library/postgres:17-alpine postgres -c shared_buffers=96MB \
  -c max_connections=20 -c work_mem=2MB -c maintenance_work_mem=32MB \
  -c effective_cache_size=256MB -c max_wal_size=512MB
ExecStop=-podman stop --time 30 hostctl-db-postgres
ExecStopPost=-podman rm -f hostctl-db-postgres
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
```

MariaDB uses the same shape with image `docker.io/library/mariadb:11.4`, mounts
`/opt/host/@data/mariadb` at `/var/lib/mysql:Z`, starts the image with its own tuning arguments,
and never publishes host ports. Docker units additionally carry
`Environment=DOCKER_HOST=unix://%t/docker.sock` so rootless Docker works from systemd user units.

## Provisioning an app database

```bash
hostctl db create api --engine postgres --write-env
hostctl db create api --engine postgres --db api_prod
```

`db create <APP> --engine <ENGINE>`:

- Validates the app name, requires the engine manifest to exist and be enabled, and verifies the
  target database name is not already in use.
- Defaults to database `<app>_db` and role `<app>_user`. A duplicate app registration or existing
  database name is rejected.
- Runs engine-specific SQL for a least-privilege role scoped to that database.
- Generates a password, stores it in the hostctl secret store (`0600`) and writes metadata to
  `@runtime/databases.json`.
- `--write-env` appends or updates `DATABASE_URL` in `@web-services/<app>/deployment.env` with
  mode `0600`.
- `--dry-run` performs no runtime calls and writes no files.

The command prints:

```text
Provisioned database 'api_db' and role 'api_user' on postgres for app 'api'
Connection: postgres://api_user:***@postgres:5432/api_db
Wrote DATABASE_URL to /opt/host/@web-services/api/deployment.env
```

The password is masked in command output. Use `hostctl db connection <app> --show-secret` when you need the plaintext URL.

## Inspecting databases

```bash
hostctl db list
hostctl db connection api
hostctl db connection api --show-secret
```

- `db list` prints installed engines under `Engines:` (`ENGINE VERSION ENABLED NETWORK IMAGE`)
  and provisioned app databases under `Application databases:`
  (`APP ENGINE DATABASE USERNAME CREATED`). Empty sections print
  `No database engines installed.` and `No application databases provisioned.`
- `db connection <APP>` masks the password in the URL by default and prints the fields App, Engine,
  Host, Port, Database, Username, Password, and URL plus a mask note. `--show-secret` reveals the
  plaintext password. `--json` returns the same fields.

## Backups

```bash
hostctl db backup postgres
```

- Runs `pg_dump` (PostgreSQL) or `mariadb-dump` (MariaDB) inside the engine container; no host
  `tar`/`gzip` binaries are required.
- Writes `@data/backups/<engine>/<engine>-YYYYMMDD-HHMMSS.sql.gz` with mode `0600`, creating the
  directory if needed.
- Prunes backups older than `backup.retentionDays`.
- If `backup.externalHook` is set, invokes it with the `BACKUP_FILE` environment variable pointing
  at the new archive. The hook must be an absolute path and must not live inside `@statics` or
  `@web-services`.
- `--dry-run` reports the planned action without writing.

### Scheduled backups

When an engine is installed with backup enabled, hostctl converts the five-field `scheduleCron`
expression to a systemd `OnCalendar=` expression and renders a timer pair:

- `hostctl-db-backup-<engine>.timer` — scheduled with `Persistent=true`.
- `hostctl-db-backup-<engine>.service` — `ExecStart=<hostctl> db backup <engine>`.

Both unit files are staged under `@units/timers/` and written into the systemd user directory;
the timer is enabled on install. Host-level `backup` fields in `@config/host.json` override the
engine manifest's `backup` block when present. You can also trigger a backup from the Web UI.

## Restore and drop (destructive)

Both destructive commands require `--yes` and an exact `--confirm <value>` that matches the target
name. Missing or mismatched confirmation exits `8` and changes nothing.

### Restore

```bash
hostctl db restore postgres postgres-20261230-020000.sql.gz --yes --confirm postgres
```

- Restores only files under the engine's backup directory; path traversal and absolute paths
  outside it are rejected.
- Takes a `pre-restore` safety snapshot before overwriting data.
- Restores from the compressed `.sql.gz` archive using the engine's client inside the container.
- `--dry-run` shows the plan without restoring.

### Drop

```bash
hostctl db drop api --engine postgres --yes --confirm api
```

- Drops the application database and its role.
- Removes the metadata entry from `@runtime/databases.json` and the stored credential.
- `--dry-run` shows the plan without changes.

## Web UI

Open **Databases** (`/databases`) in the Web UI to manage engines and app databases without the
CLI:

- **Engines** — install a disabled engine (`Postgres` / `MariaDB`), start, stop, or restart an
  engine unit (`systemctl --user` on `hostctl-db-<engine>.service`), and trigger a manual backup.
- **Application databases** — provision a database with engine, app, and optional write-env
  checkbox; drop requires typing the app name to confirm; restore requires typing the engine name
  to confirm and selecting a backup file from that engine's backup directory.
- **Backups** — lists archives in the engine backup directory.

Flash messages confirm actions, for example `Installed database engine 'postgres'`,
`Database postgres restart requested`, `Backup created: postgres-20261230-020000.sql.gz`,
`Provisioned database 'api_db' for app 'api'`, `Dropped database 'api_db' for app 'api'`, and
`Restored postgres from postgres-20261230-020000.sql.gz`. An invalid engine action returns `400`
with `Invalid action; expected start, stop, or restart`.

## Backing up and dropping safely

- Database data lives under `@data/postgres` and `@data/mariadb`; back up those directories and the
  `@config/auth`/database credential files if you need a full host backup.
- Database containers are only reachable on their internal network, never on `public-web`.
- Keep `backup.externalHook` scripts outside `@statics` and `@web-services`; hostctl never executes
  files from those directories.
