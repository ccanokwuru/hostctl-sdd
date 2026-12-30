---
title: 'The 1 GB budget: fitting a real stack onto a $5 VPS'
description: 'One vCPU, 1,024 MB of RAM, 25 GB of disk. Here is where every megabyte goes in a hostctl deployment — and the guardrails that keep the box from becoming a swap experiment.'
pubDate: 2026-12-04
author: 'hostctl maintainers'
tags: ['architecture', 'performance', 'vps']
---

A $5 VPS is still a remarkably capable machine. One vCPU and a gigabyte of RAM can serve a real website, an API, and a database for a small project — as long as the platform overhead does not eat the budget first.

Most self-hosted stacks do not fail dramatically on a 1 GB box. They fail quietly: the kernel starts swapping during deploys, the OOM killer picks the database, and the control panel is the largest process on the machine. `hostctl` starts from the opposite end: decide the budget per component, then enforce it.

## The budget, line by line

The target host is Ubuntu 24.04 minimal on 1 vCPU, 1,024 MB RAM, and 25 GB SSD.

| Component | Typical | Ceiling | Mechanism |
| :--- | :---: | :---: | :--- |
| Linux + systemd + journald | ~240 MB | — | Minimal OS; journald capped at 100 MB disk |
| Rootless runtime + conmon | ~55 MB | — | Podman default or rootless Docker |
| Caddy edge proxy | ~40 MB | 64 MB | `caddyMemoryLimit` in `host.json` |
| Primary web service | ~160 MB | 192 MB | Runtime `--memory`, Node heap capped at build time |
| Optional shared database | ~160 MB | 256 MB | Postgres tuned for low RAM, or MariaDB |
| **hostctl control plane** | **0 MB idle** | **< 15 MB active** | Socket-activated, 32 MB unit cap, idle exit |

With Caddy, one API service, one database, and static sites, the steady state lands around **460–600 MB** — leaving several hundred megabytes of headroom before swap matters.

## Where the ceilings come from

**Caddy** gets a 64 MB limit in its generated unit. The image is `caddy:2-alpine`, and all static sites are mounted read-only from `/opt/host/@statics`. Compression, TLS termination, and reverse proxying for a handful of sites do not need more.

**Web services** declare `resources.memory` and `resources.cpus` in `app.json`; hostctl passes them to the OCI runtime as `--memory` and `--cpus`. The reference Node.js image sets `NODE_OPTIONS="--max-old-space-size=160"` and uses `pnpm deploy --prod` in CI so the runtime container contains only production files. The defaults are 192 MB and 0.5 CPU.

**PostgreSQL** gets 256 MB and low-memory tuning: `shared_buffers=96MB`, `max_connections=20`, `work_mem=2MB`, `maintenance_work_mem=32MB`, `effective_cache_size=256MB`, and `max_wal_size=512MB`. It runs only if you explicitly install it. MariaDB is the alternative, not a second simultaneous engine.

**The control plane** gets nothing at rest. The web UI is socket-activated by systemd and exits after 600 seconds without requests, active log streams, or mutations. When it is running, its RSS target is under 15 MB.

## Guardrails for the inevitable spike

Static budgets are necessary but not sufficient. Two moments reliably stress a small server: installing a second database engine, and deploying a new container image.

For the first, hostctl checks total system RAM at database install time. On hosts under 1,536 MB, enabling a second engine emits a warning and requires `--force` in the CLI or an explicit confirmation in the web UI. Two database engines on a 1 GB machine is a decision, not an accident.

For the second, hostctl pulls the new image before touching the running unit. If the pull fails, nothing restarts. If it succeeds, the service is restarted and polled for health up to its configured startup timeout (90 seconds by default). A failure triggers automatic rollback to the previous image, a second health check, and a non-zero exit code that tells CI what happened.

Disk is guarded separately. `hostctl db install` schedules compressed logical backups with seven-day retention; static and service releases keep the last five versions; `hostctl infra cleanup` prunes unused images and containers but never touches volumes. The bootstrap configures a 1–2 GB swapfile with `swappiness=10` as emergency headroom, not as normal capacity. `hostctl system doctor` and the dashboard warn when disk use passes 80% or RAM plus swap passes 85%.

## What this buys you

The point is not to run the most workloads possible on the cheapest server. It is to make the cheap server predictable. When the platform has explicit limits, a deployment that would exceed the box fails at the boundary you chose — not six hours later when the OOM killer makes the choice for you.

The full design is in the [architecture reference](/docs/reference/architecture/#memory-budget). If you want to see the ceilings in practice, start with the [quick start](/docs/getting-started/quick-start/).
