# ADR-005: Structured Safe Routing DSL Over Arbitrary Caddyfile Snippets

- **Status**: Accepted
- **Date**: 2026-12-10
- **Context**: Allowing per-app `app.json` manifests (or Web UI forms) to inject arbitrary Caddy directives introduces syntax breakage risks, security bypasses (e.g., exposing internal host paths or admin APIs), and fragile string templating.
- **Decision**: Manifests express routing strictly through structured, schema-validated fields (`domains`, `wwwRedirect`, `spa`, `compression`, `subpaths`, `headers`, `websocket`). `hostctl` compiles all enabled manifests into `@config/generated/routes.caddy.tmp`, validates via the configured OCI runtime (`<runtime> exec <caddy> caddy validate`), preserves `routes.caddy.bak`, atomically swaps, and calls `caddy reload`.
- **Consequences**:
  - **Positive**: Impossible for one broken or untrusted manifest to inject arbitrary directives or take down live Caddy traffic; deterministic golden-file testing.
  - **Negative**: Exotic Caddy plugins/directives not modeled in the schema require extending `hostctl` or editing the base `Caddyfile` outside generated blocks.
  - **Mitigation**: Base `@config/Caddyfile` supports user-maintained static snippets outside `generated/*.caddy` if truly custom edge rules are ever needed.
