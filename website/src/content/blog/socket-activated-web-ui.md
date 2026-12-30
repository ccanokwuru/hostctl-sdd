---
title: '0 MB at rest: why hostctl’s web UI is socket-activated'
description: 'A dashboard is the most expensive thing on a 1 GB VPS — if it runs all the time. Here is how systemd socket activation and an idle watchdog give hostctl a zero-megabyte control plane.'
pubDate: 2026-12-30
author: 'hostctl maintainers'
tags: ['architecture', 'systemd', 'rust']
---

Every self-hosted control panel makes the same quiet promise: it will only use "a little" memory. On a 1 GB VPS, a little is a lot. A Node.js admin server sitting at 60–100 MB leaves less room for PostgreSQL, Caddy, and the application it is supposed to manage — and it is doing that work while nobody is looking at it.

`hostctl` takes a different position: an idle control plane should use zero RAM. Not "low" RAM. Zero.

## Let systemd hold the socket

The Web UI is an Axum server, but it does not run at boot. `hostctl system init` installs a systemd user socket:

```ini
[Unit]
Description=hostctl Web UI Socket

[Socket]
ListenStream=127.0.0.1:9090
NoDelay=true

[Install]
WantedBy=sockets.target
```

When nothing is happening, only `systemd --user` is listening on `127.0.0.1:9090`. It has no Rust process, no Tokio runtime, and no template engine in memory.

When a request arrives — from a browser over an SSH tunnel, or from an authenticated CI webhook — systemd starts `hostctl ui serve` and passes the listening file descriptor as FD 3 with `SD_LISTEN_FDS=1`. The `listenfd` crate lets Axum serve directly on that inherited listener. There is no second bind, no port race, and no dropped connection while the process starts.

```rust
// Simplified: hostctl/ui serve checks SD_LISTEN_FDS before binding.
if let Some(listener) = listenfd::ListenFd::from_env().take_tcp_listener(0)? {
    axum::serve(listener, app).await?;
} else {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:9090").await?;
    axum::serve(listener, app).await?;
}
```

## Leaving, gracefully

Waking up is only half the trick. The server also has to know when to leave.

`hostctl ui serve` tracks three things:

- the timestamp of the last request,
- the number of active SSE log streams,
- the number of in-flight mutations.

A background Tokio task checks every 15 seconds. When 600 seconds have passed without activity — the default `ui.idleTimeoutSecs` — and no log stream or mutation is active, it triggers a graceful Axum shutdown. The process exits with status 0, the socket returns to systemd's care, and RAM usage drops back to zero.

The SSE counter matters. Tailing logs is a long-lived request that can legitimately sit quiet for minutes. Without tracking open streams, the watchdog would kill the server in the middle of watching a deployment. The same goes for active mutations: a `hostctl` sync or image pull can take longer than the idle window.

You can tune the timeout in `@config/host.json`, or set `--idle-timeout 0` for local development so the server stays up.

## What "zero" means — and what it doesn't

Zero idle footprint applies to the control plane, not your workloads. Caddy, your web services, and any database you installed keep running, because those are the product. Only the management UI exits. That gives the 1 GB machine back its headroom exactly when it needs it most: while serving users.

The trade-off is honest: the first request after an idle period waits for a process start — roughly tens of milliseconds, not seconds — and the system requires systemd user lingering so the socket survives logout and starts at boot. `hostctl system init` and the bootstrap script handle lingering, and `hostctl system doctor` verifies it.

When the UI is awake, it is built for a tight budget too. Templates are compiled into the binary with Askama, HTMX and the Alpine CSP build are embedded as hashed assets, and there is no CDN or external font fetch. The target is under 15 MB RSS, with a 32 MB `MemoryMax` on the unit as a backstop.

## Why this matters beyond memory

A sleeping control plane is also a smaller attack surface. For most of the day, there is no HTTP server process to exploit; the only thing on the port is a systemd socket. Public exposure is opt-in, and when enabled it sits behind Caddy, Argon2id authentication, CSRF protection, login rate limiting, and optional CIDR allowlists.

The resource budget on a small VPS is a design constraint, not an optimization pass. Socket activation turns "the dashboard is down because the box ran out of memory" into a problem that cannot happen by construction. That is the kind of guarantee a 1 GB server deserves.

Want to see the numbers? Read the [architecture reference](/docs/reference/architecture/) or follow the [quick start](/docs/getting-started/quick-start/) to try it on a VPS.
