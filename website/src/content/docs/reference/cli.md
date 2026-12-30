---
title: CLI reference
description: Complete command tree, flags, defaults, exit codes, and preview stubs for the hostctl CLI.
---

The `hostctl` CLI is built with `clap`. All commands are grouped under top-level namespaces:
`system`, `apps`, `networks`, `db`, `mail`, `ext`, `routes`, `ports`, `infra`, and `ui`.

A troff man page lives at `man/hostctl.1` in the repository. Install it with:

```sh
sudo install -Dm644 man/hostctl.1 /usr/local/share/man/man1/hostctl.1
```

## Global flags

Global flags are accepted before or after any subcommand:

| Flag | Value | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `--root <PATH>` | path | `HOSTCTL_ROOT` env or `/opt/host` | Override the hostctl root directory |
| `--json` | flag | off | Print machine-readable JSON on stdout; errors are printed as `{"error": ..., "exit_code": N}` on stderr |
| `--dry-run` | flag | off | Show what would be done; honored per command as noted below |
| `--yes` | flag | off | Assume yes for confirmations |
| `--lock-timeout <SECS>` | integer | `5` | Seconds to wait for the exclusive host lock |
| `-v`, `--verbose` | repeatable | 0 | `-v` info, `-vv` debug, `-vvv` trace logging (`RUST_LOG`) |
| `-h`, `--help` | flag | | Print help (also `help` subcommand and `-V`/`--version`) |

Root resolution order: `--root`, then `HOSTCTL_ROOT`, then `/opt/host`.

### `--dry-run` caveats

`--dry-run` is not honored by every command. In the preview it is ignored by `system init`,
`system doctor`, `ui password`, `ui enable-public`, `ui disable-public`, `ui token create`, and
`ui token revoke`. `system sync --dry-run` prints discovered counts only. For deploy, routes,
databases, mail install, extensions, apps scan, and network staging in the UI, dry-run avoids
mutations as described per command.

## Exit codes

| Code | Error variant | Meaning |
| :---: | :--- | :--- |
| `0` | — | Success |
| `1` | `GeneralError`, `IoError`, `JsonError`, `NotFound`, `AlreadyExists`, `InvalidArgument`, `Cancelled`, `Unsupported` | General error or preview stub |
| `2` | `ValidationError`, `PathTraversal`, `ConfigError`, `SchemaValidationError` | Manifest/schema/config validation or path traversal |
| `3` | `DependencyConflict` | Resource still has active dependents |
| `4` | `LockContention` | Could not acquire the host lock within `--lock-timeout` |
| `5` | `DeployRolledBack` | Service deploy failed and was rolled back |
| `6` | `RollbackFailed` | Service deploy failed and rollback failed |
| `7` | `CaddyReloadFailed` | Caddy validation/swap/reload failed |
| `8` | `ConfirmationRequired` | Destructive command missing `--yes` or matching `--confirm` |

Without `--json`, errors print `Error: ...` to stderr.

## Command tree

### `system`

| Command | Options | Behavior |
| :--- | :--- | :--- |
| `system init` | `--email <EMAIL>` (optional, defaults to `admin@example.com`), `--force` | Creates the `@` directory tree, default network manifests (`public-web`, `database`, `internal`), base `@config/Caddyfile`, `@config/host.json`, and installs `hostctl-ui.socket`/`hostctl-ui.service`. `--force` overwrites config/network/Caddyfile files. Does not check linger, does not create a Caddy unit, and ignores `--dry-run`. Prints a stale `hostctl doctor` hint. |
| `system doctor` | `--verbose` (shows per-check details; global `-v` is separate) | Checks the configured OCI runtime and version (Podman >= 4.9, Docker >= 20.10), `systemctl --user`, linger, `net.ipv4.ip_unprivileged_port_start <= 25`, swap >= 1 GB, disk > 20% free or > 5 GB, journald `SystemMaxUse=100M`, and UFW rules (allow 22/80/443/25/465/587/993/4190, deny 5432/3306/9090). Exit `1` on any failure; `--json` returns `{checks:[{name,passed,details}], all_passed}`. Ignores `--dry-run`. |
| `system sync` | `--dry-run` | Scans/validates manifests and conflicts, writes `@runtime/registry.json`, compiles and stages `routes.caddy`, then attempts Caddy validation/swap/reload. Prints `Synced: ...` and `Routes validated and Caddy reloaded.` on success. Caddy failure returns exit `7` while keeping the registry and staged routes. JSON summary: `{networks, databases, statics, services, mailServers, routesStaged, caddyReloaded, caddyError}`. Never installs/starts app, database, mail, or Caddy units. |

### `apps`

| Command | Status | Options / behavior |
| :--- | :--- | :--- |
| `apps scan` | Implemented | `--format table\|json\|yaml` (default `table`). Scans manifests and updates the registry unless `--dry-run` (read-only). YAML returns `YAML output is not supported; use --json`. |
| `apps list` | Implemented | `--type-filter static\|service\|mail\|all` (default `all`), `--format table\|json\|yaml`. Uses the registry or computes a read-only view. Columns `TYPE NAME ENABLED DOMAINS`; empty output `No apps or services found.`; JSON `{statics, services, mailServers}`. YAML unsupported. |
| `apps deploy <NAME>` | Implemented | `--tag <TAG>` (alias `--release`), `--from <PATH>` (static source directory or archive), `--force`. Static: requires `--from`, otherwise exits with `Static app '<name>' requires --from <directory\|archive>`. Service: resolves tag (default current image), pulls, updates manifest/unit, restarts, health-checks, auto-rolls back on failure. `--force` is a no-op for static and does not bypass service health checks. |
| `apps rollback <NAME>` | Implemented | `--to <RELEASE>` (alias `--target`). Static: switches `current` to the target/previous release id (no Caddy reload). Service: redeploys target/previous healthy release through pull/restart/health. |
| `apps status <NAME>` | Stub | Returns `Unsupported` exit `1`. |
| `apps start <NAME>` | Stub | Returns `Unsupported` exit `1`. |
| `apps stop <NAME>` | Stub | Returns `Unsupported` exit `1`. |
| `apps restart <NAME>` | Stub | Returns `Unsupported` exit `1`. |
| `apps logs <NAME>` | Stub | Supports `-f/--follow`, `-l/--lines <N>` (default 100), `--since <TIME>` syntactically; returns `Unsupported` exit `1`. |
| `apps remove <NAME>` | Stub | `--confirm <NAME>`. Validates `--yes --confirm <name>` first (exit `8` on missing/mismatch), then returns `Unsupported` exit `1`. |

### `networks`

All `hostctl networks ...` subcommands are stubs returning `Unsupported` (exit `1`).
`networks remove` validates `--yes --confirm <name>` before reaching the stub (exit `8` if missing
or mismatched). The command shapes exist as follows:

| Command | Accepted options |
| :--- | :--- |
| `networks create <NAME>` | `--driver <DRIVER>` (default `bridge`), `--internal` |
| `networks list` | `--format table\|json\|yaml` |
| `networks inspect <NAME>` | `--format table\|json\|yaml` |
| `networks sync` | `--dry-run` |
| `networks remove <NAME>` | `--confirm <NAME>` |

Use the Web UI `/networks` page or edit `@networks/<name>.json` directly in the preview. See
[Networks](/docs/guides/networks/).

### `db`

| Command | Options | Behavior |
| :--- | :--- | :--- |
| `db install <postgres\|mariadb>` | `--force` | Installs/updates and starts the shared engine, stages/installs network + engine units, and installs/enables the backup timer. `--force` allows a second engine when RAM < 1536 MB. |
| `db create <APP>` (requires `--engine postgres\|mariadb`) | `--db <DB_NAME>` (default `<app>_db`), `--write-env` | Provisions an isolated database and least-privilege role; optionally writes `DATABASE_URL` to `@web-services/<app>/deployment.env` (`0600`). |
| `db list` | — | Lists installed engines and provisioned application databases; `--json`. |
| `db connection <APP>` | `--show-secret` | Shows connection fields/URL, masking the password unless `--show-secret` is passed. |
| `db backup <postgres\|mariadb>` | — | Writes `@data/backups/<engine>/<engine>-YYYYMMDD-HHMMSS.sql.gz` (`0600`), prunes by retention, runs `externalHook` with `BACKUP_FILE` if configured. |
| `db restore <ENGINE> <FILE>` | `--confirm <ENGINE>` | Destructive. Requires `--yes` and matching `--confirm` (exit `8` otherwise). Takes a `pre-restore` snapshot, restores the file from the engine backup directory. |
| `db drop <APP>` (requires `--engine <ENGINE>`) | `--confirm <APP>` | Destructive. Requires `--yes` and matching `--confirm` (exit `8` otherwise). Drops the database, role, metadata, and stored credential. |

See [Databases and backups](/docs/guides/databases/).

### `mail`

| Command | Options | Behavior |
| :--- | :--- | :--- |
| `mail install <NAME>` | `--hostname <FQDN>`, `--domain <DOMAIN>` (repeatable), `--image <IMAGE>`, `--tls-mode acme\|self-signed`, `--no-managesieve`, `--trusted-proxy <IP_OR_CIDR>` (repeatable) | Installs or updates the single allowed UwUMail server, writes manifest/config/env, pulls image, stages/installs units, starts the unit. Requires hostname and at least one domain on first install. Rejects a second enabled server. |
| `mail list` | — | Lists discovered mail servers (`NAME ENABLED HOSTNAME ENGINE DOMAINS`) or `No mail servers found under @infrastructure/mail/.` |

See [Mail server](/docs/guides/mail-server/).

### `ext`

| Command | Options | Behavior |
| :--- | :--- | :--- |
| `ext list` | — | Lists extension templates (`NAME VERSION ENABLED KIND DESCRIPTION`) or `No extensions found under @extensions/.`; `--json` returns manifests. |
| `ext apply <EXTENSION> <NAME>` | `--domain <DOMAIN>` (repeatable), `--image <IMAGE>` | Materializes a standard web service manifest and empty `0600` env file; validates conflicts first; does not start containers. Prints a stale `hostctl sync` hint. |

See [Extensions](/docs/guides/extensions/).

### `routes`

| Command | Options | Behavior |
| :--- | :--- | :--- |
| `routes show` | `--format table\|json\|yaml` | Prints compiled Caddy routes (or `# No enabled routes`); JSON `{compiled, activePath, active, matchesActive}`. YAML unsupported. |
| `routes validate` | `--format table\|json\|yaml` | Compiles and stages routes, then runs `caddy validate` in the Caddy container. Prints `Routes validation succeeded` or JSON `{valid, stagingPath}`. Leaves staged file in place. YAML unsupported. |
| `routes reload` | `--force` | Compiles, validates, backs up, swaps, and reloads Caddy. `--force` is accepted as a compatibility no-op; validation is never bypassed. With `--dry-run`, validates only and prints `DRY RUN: routes validated; live routes not swapped or reloaded` (JSON `{dryRun:true, valid:true, reloaded:false}`). Success prints `Routes compiled, validated, and reloaded (<path>)` (JSON `{reloaded:true, path}`). |

See [Routing and TLS](/docs/guides/routing-and-tls/).

### `ports`

All subcommands are stubs returning `Unsupported` (exit `1`):

- `ports show [--format table|json|yaml]`
- `ports allocate <SERVICE> [--port <PORT>]`
- `ports release <SERVICE>`

The optional `@runtime/ports.json` state is still read during conflict validation if present.

### `infra`

All subcommands are stubs returning `Unsupported` (exit `1`):

- `infra start [SERVICE]` / `infra stop [SERVICE]` (`caddy`, `postgres`, `mariadb`, or `all`)
- `infra status [--format table|json|yaml]`
- `infra cleanup [--containers] [--volumes] [--networks] [--releases]` (`--dry-run` accepted)

### `ui`

| Command | Options | Behavior |
| :--- | :--- | :--- |
| `ui serve` | `--listen <ADDR>`, `--idle-timeout <SECS>` | Runs the Axum Web UI, adopting the systemd socket when `SD_LISTEN_FDS` is present, else binding `--listen` or `ui.listen`. `--idle-timeout 0` disables auto-shutdown. |
| `ui password` | `--username <USER>` (default `admin`), `--password-stdin` | Sets/rotates the Argon2id admin password from stdin or two prompts. Prints `Password set for admin user '<user>' (Argon2id, stored in <path>)`; JSON `{username, updated}`. Ignores `--dry-run`. |
| `ui enable-public` (requires `--domain <FQDN>`) | `--allow-cidr <CIDR>` (repeatable; empty allows all) | Saves public exposure config and stages registry/routes only (`sync_root(root, false)`); does not reload Caddy. Prints `Public Web UI exposure enabled for '<domain>'` plus optional `Allowed CIDRs: ...`; JSON `{enabled, domain, allowedCidrs}`. Ignores `--dry-run`. Prints a stale `hostctl sync` hint. |
| `ui disable-public` | — | Resets public exposure and stages only; prints `Public Web UI exposure disabled (localhost/SSH tunnel only)`; JSON `{enabled:false}`. Ignores `--dry-run`. |
| `ui token create <LABEL>` | `--apps <APPS>` (default `*`; comma-separated names or `*`) | Creates a scoped deploy token; plaintext is printed once. Non-wildcard scopes become `["app","api","app:<name>",...]`. JSON includes the token. Ignores `--dry-run`. |
| `ui token list` | — | Lists tokens (`ID LABEL SCOPES CREATED LAST USED`) or `No deploy tokens configured.` |
| `ui token revoke <ID>` | — | Revokes by exact id, label, or unique id prefix; prints `Revoked token '<label>' (<id>)`. Ignores `--dry-run`. |

See [Web UI](/docs/guides/web-ui/) and [CI/CD deploys](/docs/guides/ci-cd/).

## Notes on stale hints

Several successful commands still print hints using ungrouped command names from earlier drafts:

- `system init` prints a `hostctl doctor` hint.
- `ext apply`, `mail install`, and `ui enable-public` print `hostctl sync` / `hostctl sync (or reload routes in the UI)` hints.
- `mail install` prints `<runtime> logs -f hostctl-mail-<name>`.

Use the actual grouped commands: `hostctl system doctor`, `hostctl system sync`, and
`journalctl --user -u hostctl-mail-<name> -f` (or runtime logs).
