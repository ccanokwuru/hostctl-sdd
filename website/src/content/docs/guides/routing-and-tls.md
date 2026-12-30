---
title: Routing and TLS
description: How hostctl compiles bounded manifest fields into validated Caddy routes, and how TLS certificates are issued.
---

Caddy is hostctl's only public edge. Manifest authors never write Caddyfile syntax; they declare a
bounded set of routing fields that hostctl compiles into `routes.caddy`.

## The no-raw-injection rule

Structured fields — `domains`, `wwwRedirect`, `root`, `index`, `spa`, `compression`, `headers`,
`subpaths`, `internalPort`, `websocket`, and mail hostnames — are the entire routing surface.

There is no `raw`, `extraCaddy`, or custom-directive field. Values are validated (hostnames,
header character sets, URL paths, slugs) so they cannot break out of the generated Caddyfile. If a
capability is not expressible in the schema, the answer is to add a typed field and validator, not
an escape hatch.

## The Caddy container

In the v0.1 preview, hostctl does **not** install or start Caddy as a systemd unit. Every routing
operation (`validate`, `reload`, and the Caddy step of `system sync`) invokes:

```text
<runtime> exec hostctl-caddy caddy validate --adapter caddyfile --config <path>
<runtime> exec hostctl-caddy caddy reload --config /etc/caddy/Caddyfile
```

The host therefore needs an existing running container named `hostctl-caddy` on the `public-web`
network with alias `caddy`, ports 80/443 (TCP and UDP 443 for HTTP/3) published, and these mounts:

| Host path | Container path |
| :--- | :--- |
| `/opt/host/@statics` | `/srv/sites` (read-only) |
| `/opt/host/@config/Caddyfile` | `/etc/caddy/Caddyfile` (read-only) |
| `/opt/host/@config/generated` | `/etc/caddy/generated` (read-only) |
| `/opt/host/@data/caddy` | `/data` |
| `/opt/host/@data/caddy-config` | `/config` |

`system init` only writes the base `@config/Caddyfile` (which imports
`/etc/caddy/generated/*.caddy`) and the host directory tree. It does not create the container.

If the container is missing, routing commands fail with exit code 7 even when the manifests are
valid.

## Compile → validate → swap → reload

Every routing transaction follows the same pipeline:

1. **Compile** deterministic output from the validated manifests into the staging file
   `@config/generated/routes.caddy.tmp`. Resources are sorted by name, headers within a block are
   sorted alphabetically, and the public Web UI block is emitted last.
2. **Validate** the staging file with `caddy validate` inside the edge container. The live
   `routes.caddy` is untouched; an invalid config never goes live. On failure the staging file is
   removed and the command exits with code 7.
3. **Back up and swap.** If an active `routes.caddy` exists, copy it to `routes.caddy.bak`, then
   atomically rename the staging file over `routes.caddy`.
4. **Reload** with `caddy reload`. If reload fails, hostctl restores the backup (or removes the new
   active file if there was no previous one), reloads Caddy again, and reports
   `CADDY_RELOAD_FAILED` (exit code 7). `system sync` keeps the registry and staged routes and
   returns exit code 7.

Manual inspection and validation:

```sh
hostctl routes show
hostctl routes validate
hostctl routes reload
```

- `routes show` prints the compiled Caddyfile (or `# No enabled routes`). `--json` returns
  `{compiled, activePath, active, matchesActive}`.
- `routes validate` writes the staging file and validates it. On success it prints
  `Routes validation succeeded` (or JSON `{valid, stagingPath}`) and leaves the staging file in
  place; it never touches the active file or reloads Caddy.
- `routes reload` compiles, validates, swaps, and reloads. `--dry-run` validates only and prints
  `DRY RUN: routes validated; live routes not swapped or reloaded` (JSON
  `{dryRun, valid, reloaded}`).
- `routes reload --force` is a no-op compatibility flag: validation is never bypassed.
- `--format yaml` is rejected (`YAML output is not supported; use --json`) on `routes show` and
  `routes validate`.

## Static site routing

Static apps must include the required base fields:

```json
{
  "schemaVersion": 1,
  "name": "site",
  "type": "static",
  "enabled": true,
  "domains": ["example.com", "www.example.com"],
  "wwwRedirect": "to-apex",
  "root": "dist",
  "index": "index.html",
  "spa": true,
  "compression": true,
  "headers": { "X-Content-Type-Options": "nosniff" },
  "subpaths": [
    { "path": "/api/*", "service": "api", "stripPrefix": false, "websocket": true }
  ]
}
```

- `wwwRedirect` only has an effect when both forms are listed in `domains`. With both
  `www.example.com` and `example.com` present, `"to-apex"` emits a permanent redirect from
  `www.example.com` to `example.com`; `"to-www"` redirects the apex to `www`; `"none"` (default)
  serves all listed domains without redirect.
- `root` is appended below `/srv/sites/<app>/current`; the compiler emits `root *` pointing at
  `/srv/sites/<app>/current[/<root>]`.
- `spa: true` adds `try_files {path} /<index>` before `file_server`, falling back to the index for
  unmatched paths while still serving existing files.
- `compression: true` emits `encode zstd gzip`.
- `headers` are added to responses and rendered sorted by header name. If no `X-Frame-Options`
  header is supplied, the compiler adds `X-Frame-Options "SAMEORIGIN"`. Names must match
  `[A-Za-z0-9-]+`; values reject `\r`, `\n`, `{`, `}`, and `;`.
- `subpaths` reverse-proxy matching paths to an enabled web service, sorted longest-prefix first so
  specific paths win over shorter ones. `stripPrefix: true` uses Caddy `handle_path` (stripping the
  matched prefix); otherwise `handle` is used. When subpaths exist, the static `file_server` is
  wrapped in a fallback `handle` block so SPA fallback cannot swallow proxied API routes.

Caddy serves the app's active release through the `current` pointer, so switching releases on
deploy/rollback does not require a Caddy reload. Note that a bare `@statics/<app>/index.html`
without a deployed release under `releases/` is not served through `current`.

## Web service routing

For services, `domains` and `internalPort` generate reverse-proxy routes to the service's
`public-web` alias (falling back to the service name when no alias is set):

```json
{
  "schemaVersion": 1,
  "name": "api",
  "type": "service",
  "enabled": true,
  "domains": ["api.example.com"],
  "image": "ghcr.io/acme/api:v1",
  "internalPort": 3000,
  "networks": [
    { "name": "public-web", "alias": "api" },
    { "name": "database" }
  ],
  "websocket": true,
  "compression": true,
  "headers": { "X-Frame-Options": "DENY" }
}
```

Requirements and conflict rules:

- Every manifest domain must be globally unique across enabled static apps, web services, mail
  servers, and the public Web UI domain.
- A web service with `domains` must share a network with Caddy (`public-web` by default) and have
  an alias (or use its name). Without `domains`, the service is private and gets no public route.
- If a service defines `health`, the compiled `reverse_proxy` block also includes Caddy active
  health checks (`health_uri`, `health_interval`, `health_timeout`).
- Ports are internal to the container network; no host port is needed or published by default.

## TLS certificates

TLS is terminated by Caddy using ACME. Configure the account email in `@config/host.json`:

```json
{
  "schemaVersion": 1,
  "acmeEmail": "you@example.com",
  "acmeStaging": false
}
```

- `system init --email <email>` sets `acmeEmail`; if omitted, `admin@example.com` is used.
- Set `acmeStaging: true` while testing to avoid Let's Encrypt rate limits; remember to turn it
  off before going live. The base Caddyfile includes the Let's Encrypt staging CA directive when
  staging is enabled.
- Point DNS for every routed hostname at the VPS and keep TCP ports 80 and 443 reachable (ACME
  HTTP-01/TLS-ALPN challenges).
- The Caddy edge container memory limit is configured by `caddyMemoryLimit` (default `64m`).

## Public UI routing

`hostctl ui enable-public --domain panel.example.com [--allow-cidr CIDR ...]` sets
`ui.publicExposure` in `host.json` and re-registers/stages routes without reloading Caddy (the CLI
prints a hint to run `hostctl sync`; use the grouped command `hostctl system sync`). The compiled
Caddyfile adds a block for the UI domain that reverse-proxies to
`host.containers.internal:<ui.listen port>`. If `allowedCidrs` is non-empty, Caddy aborts requests
whose `remote_ip` is not in the allowlist.

## Troubleshooting

| Symptom | Check |
| :--- | :--- |
| Sync reports Caddy validation failed | `hostctl routes validate`; fix manifest fields. Live routes are unchanged |
| Exit code 7 / Caddy reload failed | Confirm the `hostctl-caddy` container is running and reachable via the configured runtime |
| Certificate not issued | DNS points to host, ports 80/443 open, `acmeEmail` set, staging flag |
| 502 from a service domain | Check `systemctl --user status hostctl-svc-<name>` and `journalctl --user -u hostctl-svc-<name>`, or use the Web UI; alias matches manifest |
| Subpath proxy fails | Target service exists, is enabled, is on a shared network, and path pattern is valid |

See [Troubleshooting](/docs/reference/troubleshooting/) for more.
