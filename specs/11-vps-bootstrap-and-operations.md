# SPEC-11: VPS Bootstrap, Systemd Units & Operations

- **Status**: Normative
- **Target OS**: Ubuntu 24.04 LTS (or Debian 12+ with rootless Podman >= 4.9 or rootless Docker >= 20.10)
- **Constitution Refs**: `CONST-01`, `CONST-02`, `CONST-03`, `CONST-06`

---

## 1. Host Prerequisites (`install-vps.sh` / `hostctl doctor`)

1. **Non-root deployment user**: `deploy` (owner of the rootless OCI runtime).
2. **OCI Runtime Backend**: rootless Podman >= 4.9 (default) or rootless Docker >= 20.10, selected in `@config/host.json` via `runtime.kind` (optional `runtime.binary` override).
3. **Packages**: `uidmap`, `ca-certificates`, `curl`, `openssl`, `ufw`, plus the selected runtime packages ? Podman (`podman`, `slirp4netns`, `fuse-overlayfs`) or Docker (`docker-ce`, `docker-ce-cli`, `docker-ce-rootless-extras`). NO `nodejs`, `npm`, `pnpm`.
4. **Systemd Linger**: `sudo loginctl enable-linger deploy` (so rootless containers & `hostctl-ui.socket` survive logout and start on boot).
5. **Unprivileged Ports for Rootless Caddy**:
   - Write `/etc/sysctl.d/99-hostctl.conf`:
     `net.ipv4.ip_unprivileged_port_start=80`
   - Apply via `sudo sysctl --system`.
6. **Emergency Swap (1–2 GB)**:
   - Create `/swapfile` (1G or 2G depending on disk), `chmod 600`, `mkswap`, `swapon`, `/etc/fstab` entry, and `vm.swappiness=10`.
7. **Journald Disk Cap**:
   - `/etc/systemd/journald.conf.d/hostctl.conf`: `SystemMaxUse=100M`, `MaxRetentionSec=14day`.
8. **Firewall (UFW)**:
   - Allow `22/tcp` (or custom SSH port), `80/tcp`, `443/tcp`, `443/udp` (HTTP/3). Deny `5432`, `3306`, `9090` externally.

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

- **SPEC-11.R1**: `hostctl infra cleanup` runs `<runtime> image prune -f` and `<runtime> container prune -f` using the configured OCI runtime (NEVER `<runtime> system prune --volumes` to protect DB data).
- **SPEC-11.R2**: `hostctl doctor` & Web UI Dashboard warn when root `/` disk usage exceeds `80%` or memory+swap exceeds `85%`.
