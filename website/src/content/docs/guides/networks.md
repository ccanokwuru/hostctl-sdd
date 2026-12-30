---
title: Networks
description: Define named OCI bridge networks under @networks, how containers attach to them, and what works in the preview.
---

Networks are named OCI bridge networks stored as JSON manifests under `@networks/<name>.json`.
`hostctl` translates each enabled network into a namespaced runtime network
(`hostctl-net-<name>`) and a native systemd oneshot unit that creates it with the configured
OCI runtime.

## Preview status

In the v0.1 preview you manage networks through manifest files and the Web UI:

- Every `hostctl networks ...` CLI subcommand is currently a stub that returns `Unsupported`
  (exit `1`). `networks remove` validates `--yes --confirm <name>` before reaching the stub, so a
  missing or mismatched confirmation exits `8` first.
- The Web UI `/networks` page can create a network, list networks with their members, and remove
  an unused network.
- The ports allocator commands (`hostctl ports ...`) and schema are also present as preview
  surfaces; all `ports` CLI subcommands are stubs.

## Manifest

`/opt/host/@networks/app-net.json`:

```json
{
  "schemaVersion": 1,
  "name": "app-net",
  "driver": "bridge",
  "internal": true,
  "enabled": true
}
```

| Field | Required | Default | Notes |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `^[a-z][a-z0-9-]{0,31}$`; must equal the file name without `.json` |
| `driver` | yes | — | Only `"bridge"` is supported |
| `internal` | yes | — | `true` isolates the network from external access |
| `enabled` | yes | — | Disabled networks are not referenced by enabled workloads |

Cross-manifest validation rejects unknown or disabled network references, and database engine
manifests are never allowed to use `public-web` (see [Databases and backups](/docs/guides/databases/)).

## Default networks

`hostctl system init` writes three network manifests:

| Name | `internal` | Purpose |
| :--- | :---: | :--- |
| `public-web` | `false` | Public edge. Caddy (`hostctl-caddy`) is attached here; public web services and mail servers join it. |
| `database` | `true` | Shared database engine network for app services that declare a `database` reference. |
| `internal` | `true` | General internal-only network. |

All three use `driver: "bridge"`, `schemaVersion: 1`, and `enabled: true`.

## Runtime network name and unit

Each network renders as a native systemd oneshot unit (content carries the managed header and
SHA-256 hash like every hostctl unit):

```ini
[Unit]
Description=hostctl managed network app-net

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStartPre=-podman network rm hostctl-net-app-net
ExecStart=podman network create --driver bridge --internal hostctl-net-app-net

[Install]
WantedBy=default.target
```

- The runtime network name is always `hostctl-net-<name>`, so the same manifest works with Podman
  and Docker.
- `--internal` is added only when `internal: true`.
- `ExecStartPre` uses a leading `-`, so removing a non-existent network is not an error. Re-running
  the unit recreates the network with the declared flags.
- The unit is generated from the manifest; in the preview, unit files are staged under
  `@units/networks/` by the sync pipeline. Nothing installs or starts network units automatically
  at runtime except the database and mail install flows, which stage the units they depend on.

## Attaching workloads

- **Web services** list one or more `networks` entries:

  ```json
  "networks": [
    { "name": "public-web", "alias": "api" },
    { "name": "database" }
  ]
  ```

  If `alias` is omitted, the service name is used as the network alias. The generated service unit
  declares `Wants=`/`After=` for each `hostctl-net-<name>.service`. A service with public `domains`
  must attach to `public-web` so Caddy can reach it. A service with a `database` reference must
  join the database engine's network.

- **Database engines** attach to exactly one non-`public-web` network declared in their manifest.
  The engine container runs with `--network hostctl-net-<network> --network-alias <engine>`.

- **Mail servers** default to `networks: ["public-web"]` and run with alias `<name>` so Caddy can
  proxy the web/JMAP hostname and autoconfig endpoints to `<name>:<proxyPort>`.

- **Caddy** is expected to be an existing container named `hostctl-caddy`, running on
  `hostctl-net-public-web` with alias `caddy` (see
  [Routing and TLS](/docs/guides/routing-and-tls/)).

## Using the Web UI

Open **Networks** in the Web UI (`/networks`):

- The list shows each network's driver, internal flag, a **default** badge for `public-web`,
  `database`, and `internal`, and its members (services attached to the network and enabled
  database engines shown as `db:<engine>`).
- The create form accepts `name`, an optional `driver` (defaults to `bridge`), and an `internal`
  checkbox. It validates the name, refuses duplicates with `Network '<name>' already exists`,
  writes the manifest atomically, then runs a registry/route staging sync (`sync_root(root, false)`).
  No Caddy reload happens.
- Deleting a network checks its member list first. If it is still in use, the UI returns `409` with
  `Network '<name>' is still used by: <members>`. Unknown names return `404`. On success the
  manifest is removed and the registry/route staging sync runs again.

Both actions require an authenticated session and the CSRF token embedded in the form.

## Applying network changes

Creating or removing a network does not install or start systemd units, and it does not reload
Caddy. After changing manifests or networks, run:

```bash
hostctl system sync
```

`system sync` re-scans manifests, validates conflicts, rewrites the registry, compiles and stages
`routes.caddy`, and attempts the Caddy validate/swap/reload pipeline. It reports Caddy failures as
exit `7` while keeping the registry and staged routes. It does not install or start network units
either; see [Core concepts](/docs/getting-started/concepts/) for the exact scope of sync.
