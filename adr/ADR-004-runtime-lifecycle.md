# ADR-004: Systemd User Units + Pluggable OCI Runtime as Sole Container Lifecycle Owner

- **Status**: Accepted (supersedes the 2026-12-10 Podman-only revision)
- **Date**: 2026-12-22
- **Context**: Mixing ad-hoc `podman run -d` / `docker run -d` commands with `systemd` service units leads to drift, orphan containers after reboot, and unpredictable restart behavior. The project must also not hard-lock users to a single OCI engine: both rootless Podman and rootless Docker are viable on a 1 GB Ubuntu 24.04 VPS, and neither runtime supports Podman-specific Quadlet syntax (`.container`/`.network` files).
- **Decision**:
  - Generate **native systemd user units** (`.service`) installed into `~/.config/systemd/user/` as the exclusive container lifecycle manager. `hostctl` reconciles these units and executes `systemctl --user daemon-reload`, `start`, `stop`, and `restart`.
  - Every unit invokes the configured OCI runtime CLI (`podman` by default, `docker` optionally) with explicit argument arrays (`CONST-10`): `ExecStartPre=<runtime> pull`, `ExecStart=<runtime> run`, `ExecStop=<runtime> stop`, `ExecStopPost=<runtime> rm -f`. Network units are `Type=oneshot` units running `<runtime> network create`.
  - The runtime backend is selected in `@config/host.json` via `runtime.kind` (`"podman"` | `"docker"`, default `"podman"`) with an optional `runtime.binary` path override.
  - The backend abstraction lives in `src/runtime/` (`RuntimeKind`, `Runtime`, `RuntimeConfig`, `ContainerRuntimeCli`, `RealContainerRuntimeCli`); renderers in `src/units/renderer.rs` take a resolved `Runtime` and emit runtime-agnostic units.
  - No Quadlet `.container`/`.network` syntax is generated or required. `hostctl` does not treat the runtime as a hardcoded Podman dependency.
- **Consequences**:
  - **Positive**: Boot persistence, automatic restarts, journald log integration, cgroup v2 memory/CPU enforcement, and zero extra orchestrator daemon, independent of whether the host runs rootless Podman or rootless Docker.
  - **Positive**: Unit output is deterministic and testable cross-platform via mocked `ContainerRuntimeCli` + `SystemdUserCli`.
  - **Negative**: Rootless Caddy binding ports 80/443 requires `net.ipv4.ip_unprivileged_port_start=80`; rootless Docker requires `dockerd-rootless` and `DOCKER_HOST=unix://%t/docker.sock` (emitted automatically for Docker units).
  - **Mitigation**: Bootstrap spec (`SPEC-11`) configures the sysctl parameter and installs either rootless Podman or rootless Docker; `hostctl doctor` validates the selected runtime version (Podman >= 4.9 or Docker >= 20.10) and `systemctl --user` availability.
