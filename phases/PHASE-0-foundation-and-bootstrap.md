# Phase 0: Foundation, Core Primitives & VPS Bootstrap

- **Specs**: `SPEC-01`, `SPEC-02` (locking), `SPEC-07` (skeleton), `SPEC-11`
- **ADRs**: `ADR-001`, `ADR-004`, `ADR-007`
- **Entry Criteria**: SDD Kit reviewed and Rust toolchain (`rustc` / `cargo` stable) ready.

## Tasks

- [ ] Initialize standalone Cargo package `hostctl` with module layout from `01-ARCHITECTURE.md`.
- [ ] Implement `core::errors` (`HostctlError` mapped to exit codes `0..=8` in `SPEC-07`).
- [ ] Implement `core::config` (`HOSTCTL_ROOT` resolution, `host.json` load/save).
- [ ] Implement `core::fs` (temp-file + `fsync` + atomic `rename`, `0600` secret file writer, path-traversal guard).
- [ ] Implement `core::lock` (`flock` exclusive/shared lock on `@runtime/locks/hostctl.lock` with timeout).
- [ ] Implement `clap` CLI skeleton (`--root`, `--json`, `--dry-run`, `--yes`, `--lock-timeout`, `-v`).
- [ ] Implement `hostctl init` (creates `/opt/host/@*` directories, default `host.json`, base `Caddyfile`, default networks `public-web`, `database`, `internal`) and `hostctl doctor` (checks the configured OCI runtime (`podman` >= 4.9 or `docker` >= 20.10), `systemctl --user`, linger, `ip_unprivileged_port_start=80`, swap, disk).
- [ ] Produce `scripts/install-vps.sh` per `SPEC-11`.

## Verification Gate

- Unit tests pass for path-traversal rejection, atomic write, `0600` permissions, and `flock` contention timeout.
- `hostctl init --root /tmp/test-host` creates the full directory tree idempotently.
