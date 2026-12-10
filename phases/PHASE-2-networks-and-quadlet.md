# Phase 2: Runtime Adapters, Named Networks & Quadlet Reconciliation

- **Specs**: `SPEC-03`, `SPEC-05`, `SPEC-07` (`sync`, `deploy`, `rollback`, `remove`, `start/stop/restart`, `status`, `logs`, `network *`, `ports`, `infra *`)
- **Schemas**: `ports.schema.json`
- **Entry Criteria**: Phase 1 Verification Gate passed.

## Tasks
- [ ] Define `PodmanCli` and `SystemdUserCli` async traits using argument arrays (`CONST-10`); implement real CLI adapters + in-memory mock adapters for unit tests.
- [ ] Implement `networking::ports` (`@runtime/ports.json` allocator in `31000..=31999`, skipping reserved ports, releasing on removal).
- [ ] Implement `networking::manager` (`network create/list/inspect/sync/remove` with dependency guard `SPEC-05.R4`).
- [ ] Implement `quadlet::renderer` for `.network`, `hostctl-caddy.container`, and `hostctl-svc-<name>.container` with `# Managed by hostctl` + `hostctl-sha256` headers.
- [ ] Implement `reconcile::engine` (`hostctl sync`: diff desired vs actual, write changed Quadlets, orphan cleanup, `systemctl --user daemon-reload`, minimal restarts).
- [ ] Implement service `deploy <svc> [--tag <sha>]`, `releases.json` history, HTTP/container health poller, automatic rollback on failure, and manual `rollback`/`start`/`stop`/`restart`/`logs`/`status`.

## Verification Gate
- Golden-file snapshot tests verify deterministic `.network` and `.container` Quadlet output.
- Mocked runtime tests verify minimal-restart diffing, orphan cleanup, port allocation/release, and automatic rollback returning exit code `5`.
- Rootless Podman integration test on Linux verifies container start/health/stop via Quadlet + `systemctl --user`.
