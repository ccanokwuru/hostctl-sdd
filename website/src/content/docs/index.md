---
title: hostctl documentation
description: Learn how to install, operate, and extend hostctl — a single-binary, manifest-driven platform for 1 GB Linux VPSs.
---

<p align="center">
  <img src="/logo.svg" alt="hostctl logo" width="72" height="72" />
</p>

**hostctl** is a single Rust binary that manages containerized workloads on a resource-constrained
Linux VPS (target: **1 vCPU · 1 GB RAM · 25 GB SSD**). It combines a CLI and a socket-activated web
UI with a small set of strict guarantees:

- **Manifests are the source of truth.** Static sites, web services, networks, databases, mail
  servers, and extensions are declared as validated JSON under `/opt/host`.
- **Zero idle control-plane footprint.** `hostctl-ui.socket` holds `127.0.0.1:9090`; the web server
  starts on demand and exits after its idle timeout.
- **Native systemd units own containers.** Workloads run through rootless Podman (default) or
  rootless Docker, with explicit argument arrays and no custom supervisor.
- **Caddy routing is compiled, never injected.** Manifests describe bounded fields; hostctl
  compiles, validates, backs up, swaps, and reloads `routes.caddy`.
- **Databases stay private.** Shared PostgreSQL or MariaDB engines attach only to internal networks
  and never publish their ports.
- **Nothing is built on the VPS.** CI builds static bundles and OCI images; hostctl deploys them
  atomically with health checks and rollback.
- **OCI-agnostic packaging.** The root `Dockerfile` builds a non-root image containing the CLI and
  Web UI, and works with Docker, Podman, Buildah, nerdctl, or Kaniko.

:::caution[Preview status]
`hostctl` is at **v0.1 preview**. Specifications are complete and Phases 0–5 are implemented;
Phase 6 (release hardening, end-to-end verification, and published artifacts) is still in progress.
Build from source and run `hostctl system doctor` before relying on a host.
:::

## Start here

- **[Installation](/docs/getting-started/installation/)** — requirements, building the binary or
  the OCI-agnostic container image, and initializing `/opt/host`.
- **[Quick start](/docs/getting-started/quick-start/)** — initialize a host, deploy a static site,
  and run a health-checked web service.
- **[Core concepts](/docs/getting-started/concepts/)** — manifests, the registry, reconciliation,
  units, networks, and Caddy.

## Guides

| Guide | What it covers |
| :--- | :--- |
| [Static sites](/docs/guides/static-sites/) | `@statics` manifests, atomic releases, SPA fallback, rollback |
| [Web services](/docs/guides/web-services/) | `@web-services` manifests, image tags, health checks, logs |
| [Routing and TLS](/docs/guides/routing-and-tls/) | Structured domains, redirects, subpath proxies, Caddy pipeline |
| [Networks](/docs/guides/networks/) | Default and custom networks, membership, internal-only isolation |
| [Databases and backups](/docs/guides/databases/) | PostgreSQL/MariaDB install, app databases, backups, guarded restore/drop |
| [CI/CD deploys](/docs/guides/ci-cd/) | Scoped deploy tokens, HTTPS deploy API, SSH deploy path |
| [Web UI](/docs/guides/web-ui/) | SSH tunnel, first-run setup, public exposure, live logs, tokens |
| [Mail server](/docs/guides/mail-server/) | UwUMail workloads, fixed ports, DNS prerequisites |
| [Extensions](/docs/guides/extensions/) | Data-only service templates and `hostctl ext apply` |

## Reference

- **[CLI reference](/docs/reference/cli/)** — the full grouped command tree and global flags.
- **[Manifest schemas](/docs/reference/manifests/)** — fields, defaults, and validation rules.
- **[HTTP API](/docs/reference/http-api/)** — `/api/v1` endpoints, auth, and deploy request formats.
- **[Architecture](/docs/reference/architecture/)** — directory layout, socket activation, and the
  1 GB memory budget.
- **[Troubleshooting](/docs/reference/troubleshooting/)** — common failures and diagnostics.

Looking for design notes and trade-offs? Read the [blog](/blog/).
