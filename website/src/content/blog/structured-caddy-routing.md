---
title: 'Zero raw Caddy: routing as a validated, bounded DSL'
description: 'Hand-written Caddyfiles are expressive, convenient, and a terrible API for a deployment tool. Here is how hostctl compiles a small set of structured fields into routes.caddy — and never lets an app inject a directive.'
pubDate: 2026-12-18
author: 'hostctl maintainers'
tags: ['caddy', 'routing', 'security']
---

Caddy’s config format is one of the reasons it is a great web server: readable, compact, and powerful. It is also a liability when a deployment tool accepts configuration from application manifests. A single `import`, a path matcher in the wrong place, or a template placeholder can turn a blessed app into a proxy for anything on the host.

`hostctl` resolves that tension with a strict rule: **manifests never contain Caddy syntax**. They contain a handful of typed fields. hostctl compiles those fields into a fresh `routes.caddy` on every sync.

## The bounded DSL

For a static app, the routing surface looks like this:

```json
{
  "schemaVersion": 1,
  "name": "app",
  "type": "static",
  "domains": ["app.example.com", "www.app.example.com"],
  "wwwRedirect": "to-apex",
  "spa": true,
  "compression": true,
  "headers": { "X-Frame-Options": "SAMEORIGIN" },
  "subpaths": [
    { "path": "/api/*", "service": "api", "stripPrefix": false, "websocket": true }
  ]
}
```

That is enough to produce TLS, a canonical redirect, SPA fallback, compression, safe headers, and a reverse proxy for `/api/*` — without giving the manifest a way to say "proxy everything to 169.254.169.254".

For a web service, the relevant fields are even smaller: domains, `internalPort`, `websocket`, `compression`, and a health path. Caddy proxies to the service’s network alias on the shared `public-web` bridge network, so there is no host port to manage and no upstream IP to hard-code. For mail servers, hostctl emits the mail hostname plus `mta-sts`, `autoconfig`, and `autodiscover` names for each declared domain, all proxying to UwUMail’s internal proxy listener.

The compiler is deterministic: resources are sorted by name, sorted fields are emitted in a fixed order, and the output is a pure function of validated manifests.

## Compile, validate, swap, reload

Generating correct-looking Caddyfile syntax is not the same as knowing that Caddy will accept it in the context of the running configuration. So hostctl treats every route change as a four-step transaction:

1. **Compile** the manifests into `@config/generated/routes.caddy.tmp`.
2. **Validate** the staging file. The live `routes.caddy` is untouched. Caddy runs `caddy validate` inside the edge container against the staged config.
3. **Back up and swap.** The last active `routes.caddy` is copied to `routes.caddy.bak`, then the staging file is atomically renamed over `routes.caddy`.
4. **Reload.** hostctl runs `caddy reload`. If the reload fails, it restores the backup, reloads again, and returns a `CADDY_RELOAD_FAILED` error (exit code 7).

```text
routes.caddy.tmp  ──validate──▶  ok
        │
        ├─ routes.caddy.bak ◀── copy ── routes.caddy (last known good)
        │
        └─ atomic rename ──▶ routes.caddy ──▶ caddy reload
```

Because the backup is only replaced after a new config has been compiled, the last known-good configuration survives a bad deploy or a malformed manifest.

## Escaping is not optional

The structured DSL only stays safe if values cannot break out of the lines they are placed on. The manifest validators enforce that:

- domains must be valid hostnames — no schemes, ports, or unexpected wildcards;
- header names and values are checked against a strict character set and reject newlines, braces, semicolons, and Caddy placeholders;
- subpath values are parsed as URL paths, not free-form snippets;
- resource names and network aliases are limited to lowercase slugs.

There is no `raw` or `extraCaddy` field, and there will not be one. If a capability cannot be expressed in the structured schema, the answer is to add a typed field and validation for it — not to open an escape hatch.

## Why this is also a product feature

The safety story gets the headline, but the practical benefit is just as important: routing becomes editable in the web UI. The app detail page can expose domain, SPA, redirect, compression, and header controls because they map to a fixed schema rather than free-form text. `hostctl routes validate` can answer "would this reload succeed?" before anything is touched. And when a deploy changes only an image tag, the compiled Caddy output is identical — so routing is not reloaded at all.

Boring, inspectable, reversible configuration is what you want on a server with one gigabyte of RAM and no on-call team. Caddy still does the hard work of TLS and proxying; hostctl just makes sure the configuration it receives is the one you meant.

Next: read [the routing guide](/docs/guides/routing-and-tls/) or learn how [deployments are rolled back](/docs/guides/web-services/).
