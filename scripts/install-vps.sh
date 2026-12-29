#!/usr/bin/env bash
# hostctl VPS Bootstrap Script
# Installs and configures an Ubuntu 24.04 VPS for hostctl (SPEC-11).
# Run as root: curl -fsSL https://raw.githubusercontent.com/hostctl/hostctl/main/scripts/install-vps.sh | bash

set -euo pipefail

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m'

# Configuration
HOSTCTL_USER="deploy"
HOSTCTL_ROOT="/opt/host"
HOSTCTL_VERSION="latest"
HOSTCTL_RUNTIME="podman"   # podman (default) or docker
ACME_EMAIL=""

while [[ $# -gt 0 ]]; do
    case $1 in
        --email|-e)
            ACME_EMAIL="$2"
            shift 2
            ;;
        --user|-u)
            HOSTCTL_USER="$2"
            shift 2
            ;;
        --root|-r)
            HOSTCTL_ROOT="$2"
            shift 2
            ;;
        --version|-v)
            HOSTCTL_VERSION="$2"
            shift 2
            ;;
        --runtime)
            HOSTCTL_RUNTIME="$2"
            shift 2
            ;;
        --help|-h)
            cat <<EOF
Usage: $0 [OPTIONS]

Bootstrap an Ubuntu 24.04 VPS for hostctl.

Options:
  -e, --email EMAIL       ACME email for Let's Encrypt (required)
  -u, --user USER         System user for hostctl (default: deploy)
  -r, --root PATH         Hostctl root directory (default: /opt/host)
  -v, --version VERSION   hostctl version to install (default: latest)
      --runtime RUNTIME   OCI runtime backend: podman (default) or docker
  -h, --help              Show this help

Environment variables:
  EMAIL                   ACME email (alternative to --email)
  HOSTCTL_USER            System user (alternative to --user)
  HOSTCTL_ROOT            Root directory (alternative to --root)
  VERSION                 Version to install (alternative to --version)
  HOSTCTL_RUNTIME         Runtime backend (alternative to --runtime)
EOF
            exit 0
            ;;
        *)
            echo -e "${RED}Unknown option: $1${NC}" >&2
            exit 1
            ;;
    esac
done

ACME_EMAIL="${ACME_EMAIL:-${EMAIL:-}}"
HOSTCTL_USER="${HOSTCTL_USER:-deploy}"
HOSTCTL_ROOT="${HOSTCTL_ROOT:-/opt/host}"
HOSTCTL_VERSION="${HOSTCTL_VERSION:-${VERSION:-latest}}"
HOSTCTL_RUNTIME="${HOSTCTL_RUNTIME:-podman}"

log() { echo -e "${BLUE}[$(date '+%H:%M:%S')]${NC} $*"; }
success() { echo -e "${GREEN}[OK]${NC} $*"; }
warn() { echo -e "${YELLOW}[WARN]${NC} $*"; }
error() { echo -e "${RED}[ERROR]${NC} $*" >&2; }
fatal() { error "$*"; exit 1; }

check_root() {
    if [[ $EUID -ne 0 ]]; then
        fatal "This script must be run as root (use sudo)"
    fi
}

check_ubuntu() {
    if [[ ! -f /etc/os-release ]]; then
        fatal "Cannot detect OS version"
    fi
    # shellcheck disable=SC1091
    source /etc/os-release
    if [[ "$ID" != "ubuntu" ]] || [[ "$VERSION_ID" != "24.04" ]]; then
        warn "This script is designed for Ubuntu 24.04. Detected: ${PRETTY_NAME:-unknown}"
        read -r -p "Continue anyway? (y/N) " -n 1 reply
        echo
        if [[ ! "$reply" =~ ^[Yy]$ ]]; then
            exit 1
        fi
    fi
}

install_packages() {
    log "Installing required packages (runtime: $HOSTCTL_RUNTIME)..."
    if [[ "$HOSTCTL_RUNTIME" != "podman" && "$HOSTCTL_RUNTIME" != "docker" ]]; then
        fatal "Unsupported runtime '$HOSTCTL_RUNTIME' (expected podman or docker)"
    fi

    apt-get update
    apt-get install -y --no-install-recommends \
        uidmap \
        ca-certificates \
        curl \
        openssl \
        ufw

    if [[ "$HOSTCTL_RUNTIME" == "podman" ]]; then
        # Rootless Podman >= 4.9 (Ubuntu 24.04 default)
        apt-get install -y --no-install-recommends \
            podman \
            slirp4netns \
            fuse-overlayfs
        success "Podman rootless packages installed"
    else
        # Rootless Docker (docker-ce >= 20.10) from Docker's Ubuntu repository
        install -m 0755 -d /etc/apt/keyrings
        curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc
        chmod a+r /etc/apt/keyrings/docker.asc
        # shellcheck disable=SC1091
        source /etc/os-release
        echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/ubuntu ${VERSION_CODENAME} stable" \
            > /etc/apt/sources.list.d/docker.list
        apt-get update
        apt-get install -y --no-install-recommends \
            docker-ce \
            docker-ce-cli \
            docker-ce-rootless-extras
        success "Docker rootless packages installed"
    fi
    success "Base packages installed (no Node.js/pnpm on the VPS)"
}

create_user() {
    log "Creating user '$HOSTCTL_USER'..."
    if id "$HOSTCTL_USER" &>/dev/null; then
        warn "User '$HOSTCTL_USER' already exists"
    else
        useradd -m -s /bin/bash "$HOSTCTL_USER"
        success "User '$HOSTCTL_USER' created"
    fi

    usermod -aG sudo "$HOSTCTL_USER" 2>/dev/null || true

    log "Enabling systemd linger for '$HOSTCTL_USER'..."
    loginctl enable-linger "$HOSTCTL_USER"
    success "Linger enabled"
}

configure_sysctl() {
    log "Configuring sysctl for unprivileged ports 25/80/443..."
    cat > /etc/sysctl.d/99-hostctl.conf <<'EOF'
net.ipv4.ip_unprivileged_port_start=25
EOF
    sysctl --system >/dev/null
    success "Sysctl configured"
}

create_swap() {
    log "Creating swap file..."
    if swapon --show | grep -q "/swapfile"; then
        warn "Swap file already exists"
    else
        local swap_size_gb=2
        fallocate -l "${swap_size_gb}G" /swapfile
        chmod 600 /swapfile
        mkswap /swapfile
        swapon /swapfile
        if ! grep -q "/swapfile" /etc/fstab; then
            echo "/swapfile none swap sw 0 0" >> /etc/fstab
        fi
        success "Swap file created (${swap_size_gb}GB)"
    fi
    if ! grep -q "vm.swappiness" /etc/sysctl.d/99-hostctl.conf; then
        echo "vm.swappiness=10" >> /etc/sysctl.d/99-hostctl.conf
    fi
    sysctl -p /etc/sysctl.d/99-hostctl.conf >/dev/null
}

configure_journald() {
    log "Configuring journald disk cap (SPEC-11)..."
    mkdir -p /etc/systemd/journald.conf.d
    cat > /etc/systemd/journald.conf.d/hostctl.conf <<'EOF'
[Journal]
SystemMaxUse=100M
MaxRetentionSec=14day
EOF
    systemctl restart systemd-journald
    success "Journald configured (100M cap, 14 day retention)"
}

configure_ufw() {
    log "Configuring UFW firewall..."
    ufw --force reset
    ufw default deny incoming
    ufw default allow outgoing

    ufw allow 22/tcp comment "SSH"
    ufw allow 80/tcp comment "HTTP"
    ufw allow 443/tcp comment "HTTPS"
    ufw allow 443/udp comment "HTTP/3"
    ufw allow 25/tcp comment "SMTP (UwUMail)"
    ufw allow 465/tcp comment "SMTPS (UwUMail)"
    ufw allow 587/tcp comment "Submission (UwUMail)"
    ufw allow 993/tcp comment "IMAPS (UwUMail)"
    ufw allow 4190/tcp comment "ManageSieve (UwUMail)"

    # Database and UI ports are never exposed externally (CONST-12, CONST-14)
    ufw deny 5432 comment "PostgreSQL"
    ufw deny 3306 comment "MariaDB"
    ufw deny 9090 comment "hostctl UI"

    ufw --force enable
    success "UFW configured"
}

install_hostctl() {
    log "Installing hostctl binary..."
    local arch
    arch=$(uname -m)
    case $arch in
        x86_64) arch="x86_64" ;;
        aarch64) arch="aarch64" ;;
        *) fatal "Unsupported architecture: $arch" ;;
    esac

    local download_url
    if [[ "$HOSTCTL_VERSION" == "latest" ]]; then
        download_url="https://github.com/hostctl/hostctl/releases/latest/download/hostctl-${arch}-unknown-linux-gnu.tar.gz"
    else
        download_url="https://github.com/hostctl/hostctl/releases/download/${HOSTCTL_VERSION}/hostctl-${arch}-unknown-linux-gnu.tar.gz"
    fi

    local tmpdir
    tmpdir=$(mktemp -d)
    trap 'rm -rf "$tmpdir"' EXIT

    log "Downloading from $download_url..."
    if ! curl -fsSL "$download_url" | tar -xz -C "$tmpdir"; then
        fatal "Failed to download hostctl binary. Check version and architecture."
    fi

    mkdir -p "${HOSTCTL_ROOT}/bin"
    install -m 0755 "$tmpdir/hostctl" "${HOSTCTL_ROOT}/bin/hostctl"
    ln -sf "${HOSTCTL_ROOT}/bin/hostctl" /usr/local/bin/hostctl
    success "hostctl binary installed to ${HOSTCTL_ROOT}/bin/hostctl"
}

setup_hostctl() {
    log "Setting up hostctl directory structure..."
    mkdir -p "$HOSTCTL_ROOT"
    chown "$HOSTCTL_USER:$HOSTCTL_USER" "$HOSTCTL_ROOT"

    log "Running hostctl init..."
    sudo -u "$HOSTCTL_USER" HOSTCTL_ROOT="$HOSTCTL_ROOT" "${HOSTCTL_ROOT}/bin/hostctl" init --email "$ACME_EMAIL"
    success "hostctl initialized"
}

write_unit() {
    local path="$1"
    cat > "$path"
    chown "$HOSTCTL_USER:$HOSTCTL_USER" "$path"
    chmod 0644 "$path"
}

create_systemd_services() {
    log "Creating systemd user units (SPEC-11)..."
    local unit_dir="/home/${HOSTCTL_USER}/.config/systemd/user"
    mkdir -p "$unit_dir"

    # Remove superseded periodic timer if present.
    rm -f "${unit_dir}/hostctl-sync.timer"

    # Boot-time reconciliation (oneshot).
    write_unit "${unit_dir}/hostctl-sync.service" <<EOF
[Unit]
Description=hostctl boot-time manifest reconciliation
After=network-online.target

[Service]
Type=oneshot
ExecStart=${HOSTCTL_ROOT}/bin/hostctl sync
Environment=HOSTCTL_ROOT=${HOSTCTL_ROOT}

[Install]
WantedBy=default.target
EOF

    # Socket-activated Web UI (on-demand, zero idle footprint).
    write_unit "${unit_dir}/hostctl-ui.socket" <<EOF
[Unit]
Description=hostctl Web UI Socket

[Socket]
ListenStream=127.0.0.1:9090
NoDelay=true

[Install]
WantedBy=sockets.target
EOF

    write_unit "${unit_dir}/hostctl-ui.service" <<EOF
[Unit]
Description=hostctl Web UI (on-demand)
Requires=hostctl-ui.socket

[Service]
Type=simple
ExecStart=${HOSTCTL_ROOT}/bin/hostctl ui serve
Environment=HOSTCTL_ROOT=${HOSTCTL_ROOT}
MemoryMax=32M
Restart=no
EOF

    chown -R "$HOSTCTL_USER:$HOSTCTL_USER" "/home/${HOSTCTL_USER}/.config"

    local uid
    uid=$(id -u "$HOSTCTL_USER")
    sudo -u "$HOSTCTL_USER" XDG_RUNTIME_DIR="/run/user/${uid}" systemctl --user daemon-reload
    sudo -u "$HOSTCTL_USER" XDG_RUNTIME_DIR="/run/user/${uid}" systemctl --user enable hostctl-sync.service hostctl-ui.socket

    success "Systemd user units installed and enabled"
}

verify_installation() {
    log "Verifying installation..."
    if ! sudo -u "$HOSTCTL_USER" "$HOSTCTL_ROOT/bin/hostctl" --version &>/dev/null; then
        fatal "hostctl binary not working"
    fi

    local required_dirs=(
        "@statics"
        "@web-services"
        "@extensions"
        "@infrastructure/databases"
        "@infrastructure/mail"
        "@networks"
        "@config"
        "@config/generated"
        "@config/auth"
        "@data/caddy"
        "@data/caddy-config"
        "@data/postgres"
        "@data/mariadb"
        "@data/backups/postgres"
        "@data/backups/mariadb"
        "@data/mail"
        "@runtime/locks"
        "@units/networks"
        "@units/volumes"
        "@units/services"
        "@units/mail"
        "bin"
    )
    for dir in "${required_dirs[@]}"; do
        if [[ ! -d "$HOSTCTL_ROOT/$dir" ]]; then
            fatal "Missing directory: $HOSTCTL_ROOT/$dir"
        fi
    done

    [[ -f "$HOSTCTL_ROOT/@config/host.json" ]] || fatal "Missing host.json"
    [[ -f "$HOSTCTL_ROOT/@config/Caddyfile" ]] || fatal "Missing Caddyfile"
    [[ -f "$HOSTCTL_ROOT/@networks/public-web.json" ]] || fatal "Missing public-web network"

    log "Running hostctl doctor..."
    if ! sudo -u "$HOSTCTL_USER" HOSTCTL_ROOT="$HOSTCTL_ROOT" "$HOSTCTL_ROOT/bin/hostctl" doctor; then
        warn "Some doctor checks failed (see output above)"
    fi
    success "Installation verified"
}

main() {
    echo "============================================================"
    echo "                 hostctl VPS Bootstrap"
    echo "        Lightweight PaaS for 1 vCPU / 1 GB RAM VPS"
    echo "============================================================"

    if [[ -z "$ACME_EMAIL" ]]; then
        fatal "ACME email is required. Use --email or set EMAIL environment variable."
    fi

    check_root
    check_ubuntu
    install_packages
    create_user
    configure_sysctl
    create_swap
    configure_journald
    configure_ufw
    install_hostctl
    setup_hostctl
    create_systemd_services
    verify_installation

    echo
    echo "============================================================"
    echo "  hostctl installation complete!"
    echo "============================================================"
    echo
    echo "Next steps:"
    echo "  1. SSH to your VPS as '$HOSTCTL_USER'"
    echo "  2. Run 'hostctl doctor' to verify everything works"
    echo "  3. Add your apps to @statics/ or @web-services/"
    echo "  4. Run 'hostctl sync' to deploy"
    echo
    echo "Web UI access (via SSH tunnel):"
    echo "  ssh -L 9090:127.0.0.1:9090 $HOSTCTL_USER@your-vps-ip"
    echo "  Then open http://localhost:9090"
    echo
    echo "Configuration:"
    echo "  Root: $HOSTCTL_ROOT"
    echo "  User: $HOSTCTL_USER"
    echo "  Runtime: $HOSTCTL_RUNTIME"
    echo "  ACME Email: $ACME_EMAIL"
}

main "$@"
