# ADR-009: Data-Only Declarative Extensions Over Dynamic Plugins

- **Status**: Accepted
- **Date**: 2026-12-29
- **Context**: Operators want hostctl to accommodate third-party or site-specific "plugins/extensions" beyond built-in workloads, while remaining a single self-contained Rust binary (`CONST-04`), keeping zero idle/dynamic control-plane footprint (`CONST-02`), and preserving the no-raw-Caddy-injection, no-shell-interpolation, and no-app-script-execution invariants (`CONST-08`, `CONST-09`, `CONST-10`). Loading arbitrary native libraries, scripts, WASM, or subprocess hooks would widen the privileged attack surface and make behavior environment-dependent.
- **Decision**: Introduce a schema-validated, data-only extension manifest under `@extensions/<name>/extension.json` (`SPEC-13`). In v1 an extension has `kind: "service-template"`: a bounded recipe for image, internal port, networks, health check, resource limits, headers, and env filename. Extensions cannot carry commands, mounts, env values, scripts, or Caddy directives. `hostctl ext apply` materializes an ordinary `@web-services/<name>/app.json` which passes through existing validation, conflict checks, registry, unit rendering, and Caddy compilation. Extensions are indexed in `registry.json`.
- **Alternatives considered**:
  - **Native dynamic libraries / dylib plugins**: breaks static single-binary portability and requires unsafe ABI loading.
  - **WASM plugin runtime**: adds a large interpreter and runtime memory footprint (`CONST-01`), plus complex capability mediation.
  - **Subprocess hooks / shell plugins**: violates `CONST-09`/`CONST-10` spirit and makes safety dependent on third-party scripts.
  - **Raw Caddyfile snippets or arbitrary OCI args**: violates `CONST-08` and `CONST-10`, allowing one extension to bypass routing/security guarantees.
- **Consequences**:
  - **Positive**: Extensions are portable, auditable, deterministic JSON; they cannot execute code in the control plane, inject Caddy config, or add hidden daemons. Adding a new extension is as simple as dropping `extension.json` into `@extensions/`.
  - **Negative**: v1 cannot add entirely new runtime engines or custom protocol handlers. Such capabilities require extending the core Rust code and spec first.
  - **Mitigation**: `kind` is a closed enum in the schema so future capability types (for example mail templates or database presets) can be added deliberately with their own schema and validation, while old hostctl versions fail closed on unknown kinds.
