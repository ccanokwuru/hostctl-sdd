# ADR-007: Pluggable OCI Runtime Backend (Podman Default, Docker Optional)

- **Status**: Accepted
- **Date**: 2026-12-22
- **Context**: `hostctl` is an OCI-workload control plane, not a Podman-only tool. Users may already run rootless Docker or prefer the broader OCI ecosystem. At the same time, the 1 GB RAM target makes the default experience important: Podman is lightweight, daemonless, and the reference target for this kit.
- **Decision**:
  - Model the runtime as an explicit, validated configuration block in `@config/host.json`:
    ```json
    "runtime": { "kind": "podman", "binary": null }
    ```
    - `kind` is `"podman"` (default) or `"docker"`.
    - `binary` is an optional safe path override (no whitespace or shell metacharacters), defaulting to the kind's canonical CLI name.
  - Keep all runtime interaction behind `ContainerRuntimeCli`; provide `RealContainerRuntimeCli::podman()` and `RealContainerRuntimeCli::docker()` (plus `runtime_cli(&Runtime)`), and mock implementations for unit tests.
  - Render native systemd user units parameterized by the resolved runtime binary. Units use only flags supported by both Podman and Docker (`run`, `pull`, `stop`, `rm -f`, `network create/rm`, `--network`, `--network-alias`, `--env-file`, `--memory`, `--cpus`, `--health-*`, `-p`, `-v`).
  - Emit `Environment=DOCKER_HOST=unix://%t/docker.sock` on Docker-backed units to target the rootless Docker daemon under the user systemd instance.
  - Do not support mixing runtimes on one host in v1: a host's `runtime.kind` is authoritative for all generated units. Changing it requires re-sync and is documented as a migration in `SPEC-11`.
- **Consequences**:
  - **Positive**: Generated artifacts are OCI runtime-agnostic; switching engines is a configuration change plus `hostctl sync`, not a code change.
  - **Negative**: Docker and Podman JSON output (e.g. `network ls --format json`) differs; adapters accept both JSON arrays and newline-delimited JSON and normalize key casing.
  - **Mitigation**: Golden unit tests run for both runtimes, and the runtime adapter tests cover Docker/Podman output shapes.
