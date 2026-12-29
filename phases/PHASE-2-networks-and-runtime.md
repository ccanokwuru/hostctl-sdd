# Phase 2: OCI Runtime Adapters, Named Networks & Unit Reconciliation

- **Specs**: `SPEC-03`, `SPEC-05`, `SPEC-07` (`sync`, `deploy`, `rollback`, `remove`, `start/stop/restart`, `status`, `logs`, `network *`, `ports`, `infra *`)
- **ADRs**: `ADR-004`, `ADR-007`
- **Schemas**: `ports.schema.json`, `host.schema.json`
- **Entry Criteria**: Phase 1 Verification Gate passed.

## Tasks
- [ ] Define `ContainerRuntimeCli` and `SystemdUserCli` async traits using argument arrays (`CONST-10`); implement `RuntimeKind`/`Runtime`/`RuntimeConfig` (`podman` default, `docker` optional) from `host.json` `runtime.*`, real Podman/Docker CLI adapters + in-memory mock adapters for unit tests.
- [ ] Implement `networking::ports` (`@runtime/ports.json` allocator in `31000..=31999`, skipping reserved ports, releasing on removal).
- [ ] Implement `networking::manager` (`network create/list/inspect/sync/remove` with dependency guard `SPEC-05.R4`).
- [ ] Implement `units::renderer` for native systemd units (`hostctl-net-<name>.service`, `hostctl-caddy.service`, `hostctl-svc-<name>.service`) parameterized by the resolved runtime, with `# Managed by hostctl` + `hostctl-sha256` headers.
- [ ] Implement `reconcile::engine` (`hostctl sync`: diff desired vs actual, write changed units, orphan cleanup, `systemctl --user daemon-reload`, minimal restarts).
- [ ] Implement service `deploy <svc> [--tag <sha>]`, `releases.json` history, HTTP/container health poller, automatic rollback on failure, and manual `rollback`/`start`/`stop`/`restart`/`logs`/`status`.

## Verification Gate
- Golden-file snapshot tests verify deterministic native systemd unit output for both Podman and Docker runtimes.
- Mocked runtime tests verify minimal-restart diffing, orphan cleanup, port allocation/release, and automatic rollback returning exit code `5`.
- Rootless OCI runtime integration test on Linux (Podman and Docker variants) verifies container start/health/stop via `systemctl --user`.
