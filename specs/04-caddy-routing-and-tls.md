# SPEC-04: Caddy Routing Compiler, TLS & Safe Reload

- **Status**: Normative
- **Constitution Refs**: `CONST-08`, `CONST-10`, `CONST-11`, `CONST-14`

---

## 1. Base Caddyfile (`@config/Caddyfile`)

```caddyfile
{
    email {$ACME_EMAIL}
    admin localhost:2019
}

import /etc/caddy/generated/*.caddy
```

- **SPEC-04.R1**: If `host.acmeStaging` is `true`, emit `acme_ca https://acme-staging-v02.api.letsencrypt.org/directory` inside global options.

---

## 2. Structured Routing Compilation Rules

`RoutingGenerator::compile(registry, host_config)` deterministically sorts apps/services alphabetically by `name` and emits `@config/generated/routes.caddy.tmp`:

### 2.1 Static App Block
- **Apex / `wwwRedirect`**:
  - If `wwwRedirect == "to-apex"` and `domains` includes `example.com` and `www.example.com`, emit a redirect block `www.example.com { redir https://example.com{uri} permanent }` and serve `example.com`.
  - If `wwwRedirect == "to-www"`, emit the inverse redirect.
- **Static Serving**:
  ```caddyfile
  app.example.com {
      root * /srv/sites/app/current
      encode zstd gzip
      header {
          X-Frame-Options "SAMEORIGIN"
      }
      # Optional subpath proxies (ordered longest-prefix first):
      handle /api/* {
          reverse_proxy api:3000
      }
      handle {
          try_files {path} /index.html
          file_server
      }
  }
  ```
- **SPEC-04.R2**: When `subpaths` is non-empty, static serving MUST be wrapped in `handle { ... }` after `handle <path> { ... }` blocks so API routes are never swallowed by SPA `try_files`.
- **SPEC-04.R3**: When `subpath.stripPrefix == true`, emit `handle_path <path>` instead of `handle <path>`.

### 2.2 Web Service Block
For each enabled `WebService` with non-empty `domains`:
```caddyfile
api.example.com {
    encode zstd gzip
    reverse_proxy api:3000 {
        health_uri /health
        health_interval 30s
        health_timeout 5s
    }
}
```
- **SPEC-04.R4**: Upstream target MUST use `<network_alias>:<internalPort>` (not host IP), relying on the OCI runtime's bridge network DNS (`hostctl-net-public-web`) on the configured runtime.
- **SPEC-04.R5**: If `compression == false`, omit `encode zstd gzip`.

### 2.3 Mail Server Block

For each enabled `MailServer` (`SPEC-12`), emit one deterministic block whose address list is `hostname`, then `mta-sts.<domain>`, `autoconfig.<domain>`, `autodiscover.<domain>` for each declared domain (sorted), with `reverse_proxy <name>:<proxyPort>` on `public-web`:

```caddyfile
mail.example.com, mta-sts.example.com, autoconfig.example.com, autodiscover.example.com {
    reverse_proxy mail:8080
}
```

- **SPEC-04.R5a**: Mail routes MUST proxy to UwUMail's `proxy` listener (`proxyPort`, default `8080`), never its disabled port 80; `/.well-known/acme-challenge/` and `/.well-known/mta-sts.txt` flow through the same reverse proxy.
- **SPEC-04.R5b**: All emitted mail hostnames participate in `SPEC-02.R5` domain collision checks.

### 2.4 Opt-in Web UI Admin Block
When `host.ui.enabled == true` AND `host.ui.publicExposure.enabled == true`:
```caddyfile
panel.example.com {
    @blocked not remote_ip <allowedCidrs...>
    abort @blocked

    reverse_proxy host.containers.internal:<ui_port> {
        flush_interval -1
    }
}
```
- **SPEC-04.R6**: `flush_interval -1` MUST be set so SSE log streams (`SPEC-08`) are never buffered by Caddy.
- **SPEC-04.R7**: If `allowedCidrs` is empty, omit the `@blocked` matcher (built-in Argon2id auth in `SPEC-09` still protects every route).

---

## 3. Atomic Validation & Zero-Downtime Reload Pipeline

- **SPEC-04.R8**:
  1. Write compiled output to `@config/generated/routes.caddy.tmp`.
  2. Validate syntax inside a container/staging check **before** replacing the active file:
     - Mount or run `<runtime> exec hostctl-caddy caddy validate --config /etc/caddy/Caddyfile` (or validate a staging config against `/etc/caddy/generated/routes.caddy.tmp` using `<runtime> run --rm` / staged import so live `routes.caddy` is never touched if invalid!).
     - Preferred zero-risk mechanism: mount `@config/generated` at `/etc/caddy/generated`, validate `routes.caddy.tmp` via `<runtime> exec hostctl-caddy caddy validate --adapter caddyfile --config /etc/caddy/generated/routes.caddy.tmp` (wrapping global options or validating a combined temp `Caddyfile.validate`).
  3. Copy current `@config/generated/routes.caddy` (if present) to `routes.caddy.bak`.
  4. Atomically `rename` `routes.caddy.tmp` -> `routes.caddy`.
  5. Execute `<runtime> exec hostctl-caddy caddy reload --config /etc/caddy/Caddyfile`.
  6. If `reload` fails, restore `routes.caddy.bak` -> `routes.caddy` and re-run `caddy reload`, returning error `7` (`CADDY_RELOAD_FAILED`).
