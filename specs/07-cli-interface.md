# SPEC-07: CLI Interface Grammar, Flags & Exit Codes

- **Status**: Normative
- **Constitution Refs**: `CONST-02`, `CONST-10`, `CONST-13`

---

## 1. Global Flags

Available on all subcommands:
- `--root <path>`: Override `HOSTCTL_ROOT` (default: `$HOSTCTL_ROOT` or `/opt/host`).
- `--json`: Emit structured JSON output instead of human tables/text.
- `--dry-run`: Validate and compute diff/plan without mutating files, systemd, the OCI runtime, or Caddy.
- `--yes`: Non-interactive approval for confirmations (destructive ops still require `--confirm <name>`).
- `--lock-timeout <secs>`: Seconds to wait for advisory `flock` (default `5`).
- `-v, --verbose`: Increase `tracing` log verbosity.

---

## 2. Command Tree (`clap`)

| Group | Command | Description |
| :--- | :--- | :--- |
| **System** | `hostctl init [--email <email>]` | Initialize `HOSTCTL_ROOT` directory structure, `host.json`, base `Caddyfile`, default networks (`public-web`, `database`, `internal`), and `hostctl-ui.socket`. |
| | `hostctl doctor` | Verify the configured OCI runtime (`podman` >= 4.9 or `docker` >= 20.10), `systemctl --user`, systemd lingering, unprivileged port `80` sysctl, swap, and disk space. |
| | `hostctl sync` | Reconcile all manifests -> runtime systemd units -> systemd -> Caddy routes (`SPEC-03`, `SPEC-04`). |
| **Apps** | `hostctl scan` | Discover and validate all manifests; regenerate `@runtime/registry.json`. |
| | `hostctl list` | List registered `@statics` and `@web-services` with domains and enabled state. |
| | `hostctl status [<name>]` | Show live systemd unit state, container health, RAM/CPU usage (`<runtime> stats --no-stream`), and active release. |
| | `hostctl deploy <name> [--tag <sha>] [--from <path\|tar.gz>]` | Deploy a service image tag or static bundle with health check and auto-rollback. |
| | `hostctl rollback <name> [--to <release>]` | Roll back to previous (or named) release in history. |
| | `hostctl remove <name> [--purge-files]` | Disable/remove runtime systemd unit & Caddy route (keeps `@data/` unless explicitly confirmed). |
| | `hostctl start\|stop\|restart <name>` | Control systemd service unit for a web service. |
| | `hostctl logs <name> [-f] [-n <lines>]` | Stream or tail `journalctl --user` / `<runtime> logs`. |
| **Networks** | `hostctl network create <name> [--internal]` | Create `@networks/<name>.json` and sync the network service unit. |
| | `hostctl network list` | List networks and computed members. |
| | `hostctl network inspect <name>` | Show manifest + live `<runtime> network inspect`. |
| | `hostctl network sync` | Reconcile network service units. |
| | `hostctl network remove <name>` | Remove network if zero apps/DBs depend on it (`SPEC-05.R4`). |
| **Databases** | `hostctl db install <postgres\|mariadb>` | Install & start optional global DB engine systemd unit + backup timer. |
| | `hostctl db create <app> --engine <postgres\|mariadb> [--write-env]` | Provision isolated DB & role (`SPEC-06.R6`). |
| | `hostctl db list` | List engines and provisioned application databases. |
| | `hostctl db connection <app> [--show-secret]` | Show connection string (masked by default). |
| | `hostctl db backup <postgres\|mariadb>` | Run compressed backup + retention prune + external hook. |
| | `hostctl db restore <engine> <file> --yes --confirm <engine>` | Take safety snapshot and restore backup. |
| | `hostctl db drop <app> --engine <engine> --yes --confirm <app>` | Drop app database and role. |
| **Mail** | `hostctl mail install <name> --hostname <fqdn> --domain <domain>... [--image <ref>] [--tls-mode acme\|self-signed] [--no-managesieve] [--trusted-proxy <ip\|cidr>]...` | Install/start a first-class UwUMail server workload (`SPEC-12`); `--dry-run` mutates nothing. |
| | `hostctl mail list` | List discovered mail server manifests. |
| **Extensions** | `hostctl ext list` | List discovered declarative extension templates (`SPEC-13`). |
| | `hostctl ext apply <extension> <name> [--domain <domain>]... [--image <ref>]` | Validate and materialize an ordinary `@web-services/<name>/app.json` from an enabled service-template extension; `--dry-run` mutates nothing. |
| **Routing** | `hostctl routes show` | Print compiled `routes.caddy` (or diff against active). |
| | `hostctl routes validate` | Compile to temp file and run `caddy validate`. |
| | `hostctl routes reload` | Compile, validate, swap atomically, and reload Caddy. |
| **Ports** | `hostctl ports` | Show reserved ports and `@runtime/ports.json` allocations. |
| **Infra** | `hostctl infra start\|stop\|status` | Start/stop/inspect Caddy + enabled database engines. |
| | `hostctl infra cleanup [--dry-run]` | Prune unused runtime images/containers safely via `<runtime> image/container prune -f` (never `--volumes`). |
| **Web UI** | `hostctl ui serve [--listen <addr>] [--idle-timeout <secs>]` | Run Axum Web UI/API server (auto-detects `SD_LISTEN_FDS` socket activation). |
| | `hostctl ui password [--username <user>]` | Set or rotate Argon2id admin password interactively (or via stdin `--password-stdin`). |
| | `hostctl ui enable-public --domain <fqdn> [--allow-cidr <cidr>...]` | Opt-in to Caddy public exposure for Web UI (`SPEC-04.R6`). |
| | `hostctl ui disable-public` | Revert Web UI to localhost/SSH-tunnel only. |
| | `hostctl ui token create <label> [--apps <a,b\|*>]` | Create scoped CI/CD deploy token (prints plaintext once). |
| | `hostctl ui token list\|revoke <id>` | List or revoke CI/CD deploy tokens. |

---

## 3. Exit Codes

| Code | Name | Meaning |
| :---: | :--- | :--- |
| `0` | `OK` | Success |
| `1` | `GENERAL_ERROR` | Unexpected runtime/IO error |
| `2` | `VALIDATION_ERROR` | Manifest schema or cross-manifest conflict failure |
| `3` | `DEPENDENCY_CONFLICT` | Cannot remove resource with active dependents |
| `4` | `LOCK_CONTENTION` | Failed to acquire `flock` within timeout |
| `5` | `DEPLOY_ROLLED_BACK` | Deployment failed health check; previous release restored cleanly |
| `6` | `ROLLBACK_FAILED` | Critical: deployment AND rollback failed health check |
| `7` | `CADDY_RELOAD_FAILED` | Caddy validation or reload failed; last-known-good preserved |
| `8` | `CONFIRMATION_REQUIRED` | Destructive command invoked without `--yes --confirm <name>` |
