---
title: Architecture
description: How the single Rust binary is organized, how state flows from manifests to units and Caddy, and where the preview stops short of the full design.
---

`hostctl` is a single Rust binary containing both the CLI and the Axum Web UI/API. It manages a
rootless OCI runtime (Podman default, Docker optional) through native systemd user units and
Caddy through a compiled, validated Caddyfile. State lives on disk under `HOSTCTL_ROOT`
(default `/opt/host`, overridable with `--root` or `HOSTCTL_ROOT`).

## Module layout

| Module | Responsibility |
| :--- | :--- |
| `src/main.rs`, `src/cli/` | `clap` command tree, global flags, exit-code mapping, JSON error envelopes |
| `src/core/` | Root resolution, `HostConfig` loading/defaults, `flock` locking, atomic file writes (`temp + fsync + rename`), error types |
| `src/manifest/` | `serde` structs and custom validators mirroring `schemas/*.schema.json` |
| `src/discovery/` | Manifest scanning under `@` paths and cross-manifest conflict validation |
| `src/registry/` | Derived registry builder for `@runtime/registry.json` |
| `src/networking/` | Optional `@runtime/ports.json` loading/validation |
| `src/units/` | Deterministic native systemd unit renderer with managed marker + SHA-256 header |
| `src/runtime/` | OCI runtime and `systemctl --user`/journalctl command construction using explicit argument arrays |
| `src/routing/` | Structured Caddy compiler, staging/backup/swap pipeline, `caddy validate`/`reload` wrapper |
| `src/deploy/` | Static release deploy/rollback/archive validation; service deploy/rollback/health checks |
| `src/database/` | Engine install, provisioning, backup/restore, timers, database unit rendering |
| `src/mail/` | UwUMail install orchestration, `config.toml` rendering, mail runtime helpers |
| `src/extensions/` | Extension loading and `ext apply` materialization |
| `src/security/` | Argon2id auth, sessions, CSRF, scoped deploy tokens, rate limiting, audit log |
| `src/web/` | Axum router, middleware, SSR handlers, HTMX/SSE, embedded assets, metrics, upload handling |
| `src/reconcile/` | Reconciliation helpers |

## Filesystem layout

```text
/opt/host/
├── bin/                         # installed binary (hostctl)
├── @statics/<app>/
│   ├── app.json
│   ├── current -> releases/<id>
│   └── releases/<YYYYMMDD-HHMMSS>-<tag>/
├── @web-services/<name>/
│   ├── app.json
│   ├── deployment.env           # 0600
│   └── releases.json            # service deploy history
├── @extensions/<name>/extension.json
├── @networks/<name>.json
├── @infrastructure/
│   ├── databases/<engine>/{app.json, deployment.env}
│   └── mail/<name>/{app.json, config.toml, deployment.env}
├── @config/
│   ├── host.json
│   ├── Caddyfile                # base Caddyfile imported into container
│   ├── generated/{routes.caddy, routes.caddy.tmp, routes.caddy.bak}
│   └── auth/{users.json, session.key, tokens.json}
├── @data/
│   ├── caddy/, caddy-config/
│   ├── postgres/, mariadb/
│   ├── backups/{postgres,mariadb}/
│   └── mail/<name>/
├── @runtime/
│   ├── locks/hostctl.lock
│   ├── registry.json
│   ├── databases.json
│   └── ports.json               # optional
└── @units/
    ├── networks/, volumes/, services/, mail/, timers/
```

Generated systemd units are staged under `@units/` and installed into the systemd user directory
(`~/.config/systemd/user` by default, or `HOSTCTL_SYSTEMD_USER_DIR` / `XDG_CONFIG_HOME` when set).

## State flow

```text
JSON manifests ──scan──▶ validation ──▶ derived registry (@runtime/registry.json)
                             │
                             ├──▶ Caddy compiler ──▶ routes.caddy.tmp ──validate──▶ swap ──reload
                             │
                             └──▶ unit renderer ──▶ @units/* + systemd user dir ──▶ systemctl --user
```

Manifests are authoritative; the registry, compiled routes, generated units, and `databases.json`
are derived artifacts. Every mutating operation serializes on an exclusive `flock` at
`@runtime/locks/hostctl.lock` (`--lock-timeout` default 5 seconds; contention exits 4). File
mutations use temp-file + `fsync` + atomic rename. Secrets and env files are written with mode
`0600`.

### Validation

Discovery scans `@statics/*/app.json`, `@web-services/*/app.json`, `@networks/*.json`,
`@infrastructure/databases/*/app.json`, `@infrastructure/mail/*/app.json`,
`@extensions/*/extension.json`, and `@config/host.json`. Each manifest is parsed with
`schemaVersion: 1` and rejected on unknown fields. Cross-manifest checks enforce:

- unique resource names across statics, services, and mail servers;
- unique public domains (including derived mail hostnames and the public UI domain);
- network references exist and are enabled;
- static subpaths reference enabled services with an internal port on `public-web`;
- service database references point to installed/enabled engines on a joined network;
- no host-port collisions in `@runtime/ports.json`;
- at most one enabled mail server (fixed host ports).

Validation is fail-closed: violations return exit code `2` (HTTP `400`) before any state changes.

### Unit rendering

Units are deterministic plain text with a managed marker and content hash:

```text
# Managed by hostctl - DO NOT EDIT
# hostctl-sha256: <hex>
[Unit]
...
```

Every container unit invokes the configured runtime binary directly with an argument list
(`podman`/`docker run ...`, `stop`, `rm`, `pull`, `network create`) — no shell interpolation and no
Quadlet syntax. Network units are `Type=oneshot` services (`network rm` followed by
`network create`), container units use `Restart=always`, and `ExecStop`/`ExecStopPost` stop and
remove the named container. Service units declare `Wants=`/`After=` for their networks, database
engine, and inter-service dependencies. Docker units add `Environment=DOCKER_HOST=unix://%t/docker.sock`.

The runtime network name is `hostctl-net-<name>`; containers are named `hostctl-svc-<name>`,
`hostctl-db-<engine>`, `hostctl-mail-<name>`, and (externally run in the preview) `hostctl-caddy`.

### Routing pipeline

1. Compile enabled static apps, enabled public services, enabled mail servers, and the optional UI
   block from validated structured fields only. Blocks are sorted deterministically; the UI block
   is appended last.
2. Write `@config/generated/routes.caddy.tmp`.
3. Run `<runtime> exec hostctl-caddy caddy validate --adapter caddyfile --config
   /etc/caddy/generated/routes.caddy.tmp`.
4. Copy the active routes to `routes.caddy.bak`, atomically swap the validated file into
   `routes.caddy`.
5. Run `<runtime> exec hostctl-caddy caddy reload --config /etc/caddy/Caddyfile --adapter
   caddyfile`.
6. If validation fails, the active file is untouched and the staging file is removed. If reload
   fails, the backup is restored and reloaded, and `CaddyReloadFailed` (exit 7 / HTTP 502) is
   returned.

There is no raw Caddy injection field.

### Deploy pipelines

- **Static**: validate manifest/source; create release id
  `YYYYMMDD-HHMMSS-<sanitized tag or 7-char uuid>`; stage into `releases/.staging-<uuid>`; copy a
  source directory or safely extract `.tar.gz`/`.tgz`/`.tar`/`.zip` with Zip/Tar Slip, symlink, and
  size checks; rename into place; atomically flip `current`; prune releases beyond
  `staticRetention` (keeping current). A failure removes the staging/orphan release.
- **Service**: validate manifest and tag; pull the new image before mutating files; atomically write
  the manifest image; render and install `hostctl-svc-<name>.service`; `daemon-reload`; restart;
  poll `wget -qO- http://127.0.0.1:<internalPort><health.path>` inside the container up to
  `startupTimeoutSecs` (default 90). On failure, restore the previous manifest bytes and previous
  unit (or render it), restart, and health-check again; record `rolled_back` (exit 5) or
  `rollback_failed` (exit 6). On success, append a `healthy` entry to `releases.json` capped by
  `releaseRetention`.

## Container image

The root `Dockerfile` (with `docker-entrypoint.sh`) packages the binary for any OCI-compatible
builder/runtime: Docker, Podman, Buildah, nerdctl, or Kaniko.

- **Multi-stage build**: `docker.io/library/rust:1-bookworm` compiles
  `cargo build --release --bin hostctl`; `docker.io/library/debian:bookworm-slim` runtime adds only
  `ca-certificates`, `curl`, and `socat`.
- **Portable recipe**: fully qualified base images, no `# syntax` directive, no BuildKit-only
  heredocs or cache mounts, and multi-arch base images (amd64/arm64).
- **Runtime contract**: binary at `/usr/local/bin/hostctl`, entrypoint at
  `/usr/local/bin/docker-entrypoint.sh`, numeric non-root user `10001:10001`, `VOLUME /opt/host`,
  `EXPOSE 9090`, `STOPSIGNAL SIGTERM`, and OCI `org.opencontainers.image.*` labels.
- **Entrypoint**: no arguments bootstraps `hostctl system init` when `@config/host.json` is missing, then
  runs `ui serve --listen 127.0.0.1:${HOSTCTL_UI_INTERNAL_PORT:-9091}`. Because `SPEC-01.R4`
  forbids axum from binding `0.0.0.0`, `socat` forwards `${HOSTCTL_UI_PORT:-9090}` to that loopback
  listener, so ordinary port publishing works without host-network mode. Explicit arguments skip
  the bootstrap and are `exec`'d directly as `hostctl <args>`.
- **Healthcheck**: `curl` against `/api/v1/health` on the published container port (preserved by
  Docker; Podman's default OCI format drops Docker healthcheck metadata unless built with
  `--format docker`).
- **Environment**: `HOSTCTL_ROOT`, `HOSTCTL_ACME_EMAIL`, `HOSTCTL_UI_PORT`,
  `HOSTCTL_UI_INTERNAL_PORT`, `HOSTCTL_UI_IDLE_TIMEOUT` (default `0` in the container),
  `HOSTCTL_ADMIN_USER`, `HOSTCTL_ADMIN_PASSWORD`, and `RUST_LOG`.
- **Scope**: the image carries hostctl (CLI + Web UI + embedded assets) only; host-coupled
  operations still rely on the host's `systemd --user`, rootless OCI runtime, Caddy container, and
  `ufw`. Because no runtime CLI or host Caddy container is visible inside the container,
  `system sync` writes the registry and stages `routes.caddy`, then reports
  `Failed to run podman exec for caddy validate: No such file or directory (os error 2)`; `doctor`
  similarly reports the missing host tools. This applies from Windows Podman/Docker Desktop too and
  is expected for a container-only environment.
- **Reference API**: `Dockerfile.api` builds the example Turborepo Node service with
  `pnpm deploy --prod` and works with the same OCI builders.

## Web UI process model

- `ui serve` adopts systemd socket activation (`SD_LISTEN_FDS` FD 3) or binds the configured
  loopback address. No background daemon runs when idle: the server exits after `ui.idleTimeoutSecs`
  (default 600) of inactivity, polled every 15 seconds; SSE streams and in-flight mutations pause
  the idle check. Ctrl-C also stops it.
- HTML is rendered server-side with Askama; assets (`htmx.min.js`, `alpine-csp.min.js`, `app.css`,
  `app.js`) are embedded in the binary and served at hashed `/assets/<hash>/<file>` URLs.
- Middleware layers: security headers on all responses, activity tracking, then auth and CSRF on
  protected routes. Auth runs before CSRF.
- Sessions are signed cookies (HMAC-SHA256 using `@config/auth/session.key`); passwords are
  Argon2id hashes; permissions/modify routes are same-origin and CSRF-protected.
- The UI does not hold the host lock while serving; each mutation acquires the exclusive lock
  non-blockingly and returns `409` if the host is busy.
- The public UI Caddy block is compiled last. With `allowedCidrs` set, it wraps the proxy in a
  `@blocked not remote_ip <cidrs>` guard.

## Preview implementation notes

The following are intentional gaps in the v0.1 preview compared with the full specification:

- Stub CLI namespaces: `apps status|start|stop|restart|logs|remove`, all `networks`, `ports`, and
  `infra` subcommands return `Unsupported` (exit 1).
- `system sync` writes the registry and stages/reloads Caddy routes only; it does not install or
  start network, service, database, mail, or Caddy systemd units.
- No code installs or starts a Caddy unit; `render_caddy_service_unit` exists in the renderer but is
  only exercised by tests. Caddy is expected to be an existing container named `hostctl-caddy`.
- `system init` installs only the UI socket/service units and does not enable linger.
- `ui enable-public`/`disable-public` and UI network/settings actions stage registry and routes
  without reloading Caddy (settings does reload when public exposure settings change).
- Several CLI success messages still use older ungrouped command names in their hints.
- The YAML output option on implemented list/show commands returns `Unsupported`.
- Port allocation is schema/validation-only; the allocator CLI is stubbed.
- Mail server management is limited to install and list; DNS/firewall configuration is manual.
