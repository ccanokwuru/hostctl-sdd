# ADR-001: Implement `hostctl` as a Single Rust Binary

- **Status**: Accepted
- **Date**: 2026-12-10
- **Context**: The target VPS has 1 vCPU and 1 GB RAM. Earlier discussion considered TypeScript/Node.js vs Rust for `hostctl`. Additionally, `hostctl` now includes a web-based management UI alongside its CLI.
- **Decision**: Implement `hostctl` in **Rust** (`clap`, `tokio`, `serde`/`serde_json`, `axum`, `tracing`, `thiserror`/`anyhow`) as a single self-contained binary without Docker SDKs or Node.js runtime dependencies.
- **Consequences**:
  - **Positive**: Zero runtime interpreter overhead (~2–15 MB RSS when running vs ~60–120 MB for a Node.js process); fast CLI cold-starts (< 10 ms); strong compile-time type safety for manifest parsing and reconciliation; single static/portable binary to deploy on the VPS.
  - **Negative**: Longer initial compile time in CI; contributors must write Rust rather than TypeScript.
  - **Mitigation**: Keep OCI runtime/systemd/Caddy integrations behind narrow CLI wrapper traits (`ContainerRuntimeCli`, `SystemdUserCli`, `CaddyCli`) so business logic is fast to compile and unit-test without Linux containers.
