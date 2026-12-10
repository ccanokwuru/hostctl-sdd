# ADR-004: Rootless Podman + Systemd Quadlet as Sole Container Lifecycle Owner

- **Status**: Accepted
- **Date**: 2026-12-10
- **Context**: Mixing ad-hoc `podman run -d` commands with `systemd` service units leads to drift, orphan containers after reboot, and unpredictable restart behavior.
- **Decision**: Use **rootless Podman** with **systemd Quadlet** (`.network`, `.volume`, `.container` files installed into `~/.config/containers/systemd/`) as the exclusive container lifecycle manager. `hostctl` reconciles Quadlet files and executes `systemctl --user daemon-reload`, `start`, `stop`, and `restart`.
- **Consequences**:
  - **Positive**: Native boot persistence, automatic restarts, journald log integration, clean cgroup v2 `MemoryMax`/`CPUQuota` enforcement, and zero extra orchestrator daemon.
  - **Negative**: Rootless Caddy binding ports 80/443 requires `net.ipv4.ip_unprivileged_port_start=80` on the host; Quadlet syntax varies slightly across Podman versions (requires Podman >= 4.9 / Ubuntu 24.04+).
  - **Mitigation**: Bootstrap spec (`SPEC-11`) sets the sysctl parameter and verifies Podman/Quadlet version compatibility during `hostctl doctor` / `init`.
