# SPEC-11: VPS Bootstrap, Systemd Units & Operations

- **Status**: Normative
- **Target OS**: Ubuntu 24.04 LTS (or Debian 12+) with rootless Podman >= 4.9 (default) OR rootless Docker >= 20.10
- **Constitution Refs**: `CONST-01`, `CONST-02`, `CONST-03`, `CONST-06`

---

## 1. Host Prerequisites (`install-vps.sh` / `hostctl doctor`)

1. **Non-root deployment user**: `deploy` (owner of the rootless OCI runtime and user systemd units).
2. **Packages** (choose one runtime backend; never both active on the same host):
   - **Podman (default)**: `podman`, `uidmap`, `slirp4netns`, `fuse-overlayfs`
   - **Docker (optional)**: `docker-ce`, `docker-ce-rootless-extras`, `uidmap`, `fuse-overlayfs` (configured for rootless operation via `dockerd-rootless-setuptool.sh install`, so containers run under `systemctl --user`)
   - **Common always required**: `ca-certificates`, `curl`, `openssl`, `ufw` (NO `nodejs`, `npm`, `pnpm`).
   - The selected backend is recorded in `@config/host.json` as `runtime.kind` (`"podman"` default or `"docker"`) with optional `runtime.binary` override.
3. **Systemd Linger**: `sudo loginctl enable-linger deploy` (so rootless containers & `hostctl-ui.socket` survive logout and start on boot).
4. **Unprivileged Ports for Rootless Caddy**:
   - Write `/etc/sysctl.d/99-hostctl.conf`:
     `net.ipv4.ip_unprivileged_port_start=80`
   - Apply via `sudo sysctl --system`.
5. **Emergency Swap (1–2 GB)**:
   - Create `/swapfile` (1G or 2G depending on disk), `chmod 600`, `mkswap`, `swapon`, `/etc/fstab` entry, and `vm.swappiness=10`.
6. **Journald Disk Cap**:
   - `/etc/systemd/journald.conf.d/hostctl.conf`: `SystemMaxUse=100M`, `MaxRetentionSec=14day`.
7. **Firewall (UFW)**:
   - Allow `22/tcp` (or custom SSH port), `80/tcp`, `443/tcp`, `443/udp` (HTTP/3). Deny `5432`, `3306`, `9090` externally.

### 1.1 Runtime Selection & Migration

- `runtime.kind` applies to every generated unit on the host; mixing Podman and Docker workloads on one host is out of scope for v1.
- Switching `runtime.kind` requires stopping/removing old managed units (`systemctl --user stop` + unit cleanup via `hostctl sync` with the new runtime), then reconciling with the new backend. Bind mounts under `@data/` are runtime-neutral; container image/network state is rebuilt by the new runtime.
- Docker-backed units include `Environment=DOCKER_HOST=unix://%t/docker.sock` so `systemctl --user` talks to the user's rootless Docker daemon.

---

## 2. Systemd User Units Installed by `hostctl init`

### 2.1 Socket Activation (`~/.config/systemd/user/hostctl-ui.socket`)

```ini
[Unit]
Description=hostctl Web UI Socket

[Socket]
ListenStream=127.0.0.1:9090
NoDelay=true

[Install]
WantedBy=sockets.target
```

### 2.2 Web UI Service (`~/.config/systemd/user/hostctl-ui.service`)

```ini
[Unit]
Description=hostctl Web UI (on-demand)
Requires=hostctl-ui.socket

[Service]
Type=simple
ExecStart=/opt/host/bin/hostctl ui serve
Environment=HOSTCTL_ROOT=/opt/host
MemoryMax=32M
Restart=no
```

### 2.3 Boot-Time Reconciliation (`~/.config/systemd/user/hostctl-sync.service`)

```ini
[Unit]
Description=hostctl boot-time manifest reconciliation
After=network-online.target

[Service]
Type=oneshot
ExecStart=/opt/host/bin/hostctl sync
Environment=HOSTCTL_ROOT=/opt/host

[Install]
WantedBy=default.target
```

---

## 3. Disk & Image Pruning (`25 GB SSD` Guard)

- **SPEC-11.R1**: `hostctl infra cleanup` runs `<runtime> image prune -f` and `<runtime> container prune -f` (NEVER `<runtime> system prune --volumes` to protect DB data).
- **SPEC-11.R2**: `hostctl doctor` & Web UI Dashboard warn when root `/` disk usage exceeds `80%` or memory+swap exceeds `85%`.
