---
title: Installation
description: Requirements and steps to build hostctl from source and initialize a VPS in the v0.1 preview.
---

## Preview status

`hostctl` is in **v0.1 preview**. Phases 0–5 are implemented; Phase 6 (release hardening, end-to-end
verification, and published artifacts) is still in progress. Until release artifacts are published,
build the binary from source.

## Host requirements

| Requirement | Notes |
| :--- | :--- |
| Linux VPS | Target: Ubuntu 24.04 or Debian 12+, 1 vCPU, 1 GB RAM, 25 GB disk |
| systemd user session | The operating user must have `systemctl --user` and lingering enabled |
| Rootless OCI runtime | Podman **4.9+** (default) or rootless Docker **20.10+**; selected by `runtime.kind` |
| Caddy container (routing) | An existing `hostctl-caddy` container on the `public-web` network. Route validation and reload run `caddy validate` / `caddy reload` through `<runtime> exec hostctl-caddy ...` |
| Doctor utilities | `loginctl`, `sysctl`, `swapon`, `df`, and `ufw` are used by `hostctl system doctor` |
| Domains + DNS | Domains for public apps point at the VPS; TCP 80/443 reachable for ACME |

`hostctl` itself does **not** require Node.js, npm, or any build tooling on the VPS. Static sites and
OCI images are built in CI.

:::note[Caddy in the preview]
`system init` creates the base Caddyfile and the host directory tree, but it does **not** install or
start a Caddy service. Routing operations expect a running `hostctl-caddy` container like the one
described in [Routing and TLS](/docs/guides/routing-and-tls/#the-caddy-container).
:::

## Install

Choose one of the install methods below.

### One shell script (from README)

```sh
# Install (one shell script, no build tools needed)
curl -fsSL https://hostctl.dev/install.sh | sh
```

### Directly from GitHub (from README)

```sh
# Or install directly from GitHub
curl -fsSL https://raw.githubusercontent.com/ccanokwuru/hostctl-sdd/main/scripts/install-vps.sh | sh
```

### Build from source

On a workstation or build host (Rust toolchain required):

```sh
git clone https://github.com/ccanokwuru/hostctl-sdd.git
cd hostctl-sdd
cargo build --release

# Confirm the binary
./target/release/hostctl --version
./target/release/hostctl --help
```

Then install the binary on the VPS:

```sh
scp target/release/hostctl deploy@your-vps:/tmp/hostctl
ssh deploy@your-vps
sudo install -m 0755 /tmp/hostctl /usr/local/bin/hostctl
```

From a repository checkout, install the CLI man page (view it with `man hostctl`):

```sh
sudo install -Dm644 man/hostctl.1 /usr/local/share/man/man1/hostctl.1
```

The release profile uses `opt-level = "z"`, LTO, and symbol stripping. The architecture target is a
stripped binary at or below **15 MB**.

### Container image (OCI-agnostic)

The repository root ships a `Dockerfile` and `docker-entrypoint.sh` that compile the single
`hostctl` binary (CLI + embedded Web UI) into a small Debian runtime image. The recipe uses fully
qualified base images (`docker.io/library/rust:1-bookworm` and
`docker.io/library/debian:bookworm-slim`) and no BuildKit-only syntax, so the same build works with
Docker, Podman, Buildah, nerdctl, or Kaniko:

```sh
# Build with Docker or Podman — identical image
docker build -t hostctl:local .
# or: podman build -t hostctl:local .

# Serve the Web UI on http://127.0.0.1:9090 (first boot runs `hostctl system init` on an empty volume)
docker run --rm -p 127.0.0.1:9090:9090 \
  -e HOSTCTL_ADMIN_USER=admin -e HOSTCTL_ADMIN_PASSWORD='change-me-now' \
  -v hostctl-data:/opt/host hostctl:local

# Pass any CLI subcommand straight through to the binary
docker run --rm -v hostctl-data:/opt/host hostctl:local doctor --json
```

- State (`@config`, `@statics`, `@web-services`, `@data`, …) persists in the `/opt/host` volume
  (`HOSTCTL_ROOT`).
- The runtime image runs as non-root numeric UID/GID `10001:10001` and declares a `HEALTHCHECK`
  against `/api/v1/health`. Docker preserves it; Podman's default OCI image format ignores
  Docker healthcheck metadata unless built with `podman build --format docker`. The entrypoint
  always verifies `/api/v1/health` before opening the proxy.
- `SPEC-01.R4` forbids `ui serve` from binding `0.0.0.0`, so the entrypoint runs it on
  `127.0.0.1:${HOSTCTL_UI_INTERNAL_PORT:-9091}` and uses `socat` to forward
  `${HOSTCTL_UI_PORT:-9090}`. Ordinary port publishing works across OCI runtimes without
  host-network mode.
- `HOSTCTL_UI_IDLE_TIMEOUT` defaults to `0` inside the container (auto-shutdown disabled);
  `HOSTCTL_ACME_EMAIL` seeds the first-boot `hostctl system init --email` value.
- The image packages hostctl only. Host checks and workload management that depend on
  `systemd --user`, rootless Podman/Docker, `hostctl-caddy`, or `ufw` still require a Linux host
  with those prerequisites. Inside the container, `doctor` checks fail with missing host tools,
  and `system sync` stages the registry/routes but fails Caddy validation with
  `Failed to run podman exec for caddy validate: No such file or directory (os error 2)` because
  no runtime CLI or Caddy container is visible. This is expected — including on Windows Podman or
  Docker Desktop — and is not a problem with the image.

:::caution[Preview status]
In the v0.1 preview, `scripts/install-vps.sh` is still being aligned with the current grouped CLI,
and `https://hostctl.dev/install.sh` is not yet a published release artifact. If those commands are
not available yet, use the build-from-source path and run `hostctl system doctor` to verify the
host.
:::

## Initialize the host

Run initialization as the non-root operating user (not `root`) that owns the workloads:

```sh
hostctl system init --email you@example.com
```

`system init` creates the `/opt/host` directory tree, default network manifests, host configuration
(`@config/host.json`), the base Caddyfile, and — on Unix hosts — the socket-activated Web UI units
`hostctl-ui.socket` and `hostctl-ui.service` in the user systemd directory. The `--email` value is
stored as `acmeEmail`; if omitted, `admin@example.com` is written and should be corrected in
`host.json` or the Web UI Settings page.

Use `--root <PATH>` or `HOSTCTL_ROOT` to manage a different root directory. `--force` overwrites an
existing configuration. `system init` does **not** check systemd lingering; verify it with `system
doctor` or `loginctl`.

Then check prerequisites:

```sh
hostctl system doctor --verbose
```

`system doctor` checks the configured runtime version, `systemctl --user`, lingering, the
unprivileged port start (`<= 25`), swap (`>= 1 GB`), disk space, the journald cap, and UFW rules. It
exits non-zero if any check fails. `--json` returns `{ "checks": [...], "all_passed": bool }`.

## What gets created

At the default root (`/opt/host`, configurable via `HOSTCTL_ROOT` / `--root`):

```text
/opt/host/
├── @statics/                 static app manifests, releases, and current symlink
├── @web-services/            web service manifests and deployment.env files
├── @extensions/              optional data-only extension templates
├── @infrastructure/
│   ├── databases/            shared PostgreSQL/MariaDB engine manifests
│   └── mail/                 UwUMail manifests, rendered config, env files
├── @networks/                network manifests (public-web, database, internal)
├── @config/
│   ├── host.json             host configuration
│   ├── Caddyfile             base Caddyfile importing generated/*.caddy
│   ├── generated/            routes.caddy and staging files
│   └── auth/                 users, sessions, tokens (mode 0600)
├── @data/
│   ├── caddy/                Caddy data
│   ├── caddy-config/         Caddy config storage
│   ├── postgres/             PostgreSQL data
│   ├── mariadb/              MariaDB data
│   ├── backups/postgres/     compressed PostgreSQL backups
│   ├── backups/mariadb/      compressed MariaDB backups
│   └── mail/                 mail server data
├── @runtime/
│   ├── registry.json         derived state (rebuilt by scan/sync)
│   ├── ports.json            optional host-port allocations
│   └── locks/                hostctl.lock (mode 0600)
├── @units/
│   ├── networks/             staged network units
│   ├── volumes/              staged volume units
│   ├── services/             staged web service units
│   └── mail/                 staged mail units
└── bin/                      optional managed binary location
```

`@config/auth`, `@runtime/locks`, and credential files are created with mode `0600`. See
[Architecture](/docs/reference/architecture/) for the full layout and invariants.

## Enable lingering

For the systemd user manager to run services and the socket at boot without an active login:

```sh
sudo loginctl enable-linger "$USER"
```

`hostctl system init` does not enable or check lingering. `hostctl system doctor` reports it as a
failed check if it is missing.

## Uninstall / reset

There is no destructive one-shot uninstall command. To reset a test host, stop generated
`hostctl-*` systemd user units, then remove or back up `/opt/host` manually. Never delete `@data` or
`@data/backups` on a host with data you need.

## Next

- [Quick start](/docs/getting-started/quick-start/)
- [CLI reference](/docs/reference/cli/)
- [Manifest reference](/docs/reference/manifests/)
