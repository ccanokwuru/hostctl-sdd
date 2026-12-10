# ADR-002: Systemd Socket-Activated Web UI with Idle Shutdown

- **Status**: Accepted
- **Date**: 2026-12-10
- **Context**: A web-based UX makes inspecting apps, editing `.env` values, viewing logs, and triggering deploys much easier than SSH+JSON editing, yet an always-on control-plane daemon wastes scarce RAM on a 1 GB VPS.
- **Decision**: Run the `axum` Web UI/API server via **`systemd --user` socket activation** (`hostctl-ui.socket` -> `hostctl ui serve`), paired with an **idle watchdog** that gracefully shuts down the process after `idleTimeoutSecs` (default `600s`) with zero active HTTP requests, locks, or SSE log streams.
- **Consequences**:
  - **Positive**: **0 MB RAM consumed at rest**; seamless cold-start (< 50 ms) when the browser or CI webhook hits the socket; no separate daemon binary to manage.
  - **Negative**: Requires `systemd` user lingering (`loginctl enable-linger`) and passing `SD_LISTEN_FDS` socket file descriptors; first request after idle incurs a ~20–50 ms process start.
  - **Mitigation**: `hostctl init` / `install-vps.sh` configures lingering and installs both `.socket` and `.service` units automatically; fallback standalone `hostctl ui serve --listen 127.0.0.1:9090` mode remains available for local dev/testing.
