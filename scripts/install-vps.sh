#!/usr/bin/env bash
# hostctl VPS Bootstrap Script
# Installs and configures a Ubuntu 24.04 VPS for hostctl
# Run as root: curl -fsSL https://raw.githubusercontent.com/hostctl/hostctl/main/scripts/install-vps.sh | bash

set -euo pipefail

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

# Configuration
HOSTCTL_USER="deploy"
HOSTCTL_ROOT="/opt/host"
HOSTCTL_VERSION="latest"  # Can be overridden with VERSION=xxx
ACME_EMAIL=""              # Required, can be set via EMAIL=xxx

# Parse arguments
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
        --help|-h)
            cat <<EOF
Usage: $0 [OPTIONS]

Bootstrap a Ubuntu 24.04 VPS for hostctl.

Options:
  -e, --email EMAIL       ACME email for Let's Encrypt (required)
  -u, --user USER         System user for hostctl (default: deploy)
  -r, --root PATH         Hostctl root directory (default: /opt/host)
  -v, --version VERSION   hostctl version to install (default: latest)
  -h, --help              Show this help

Environment variables:
  EMAIL                   ACME email (alternative to --email)
  HOSTCTL_USER            System user (alternative to --user)
  HOSTCTL_ROOT            Root directory (alternative to --root)
  VERSION                 Version to install (alternative to --version)

Example:
  sudo $0 --email admin@example.com
EOF
            exit 0
            ;;
        *)
            echo -e "${RED}Unknown option: $1${NC}"
            exit 1
            ;;
    esac
done

# Use environment variables as fallback
ACME_EMAIL="${ACME_EMAIL:-${EMAIL:-}}"
HOSTCTL_USER="${HOSTCTL_USER:-${HOSTCTL_USER:-deploy}}"
HOSTCTL_ROOT="${HOSTCTL_ROOT:-${HOSTCTL_ROOT:-/opt/host}}"
HOSTCTL_VERSION="${HOSTCTL_VERSION:-${VERSION:-latest}}"

log() {
    echo -e "${BLUE}[$(date '+%H:%M:%S')]${NC} $*"
}

success() {
    echo -e "${GREEN}✓${NC} $*"
}

warn() {
    echo -e "${YELLOW}⚠${NC} $*"
}

error() {
    echo -e "${RED}✗${NC} $*" >&2
}

fatal() {
    error "$*"
    exit 1
}

# Check if running as root
check_root() {
    if [[ $EUID -ne 0 ]]; then
        fatal "This script must be run as root (use sudo)"
    fi
}

# Check Ubuntu version
check_ubuntu() {
    if [[ ! -f /etc/os-release ]]; then
        fatal "Cannot detect OS version"
    fi

    source /etc/os-release
    if [[ "$ID" != "ubuntu" ]] || [[ "$VERSION_ID" != "24.04" ]]; then
        warn "This script is designed for Ubuntu 24.04. Detected: $PRETTY_NAME"
        read -p "Continue anyway? (y/N) " -n 1 -r
        echo
        if [[ ! $REPLY =~ ^[Yy]$ ]]; then
            exit 1
        fi
    fi
}

# Install required packages
install_packages() {
    log "Installing required packages..."

    # Install OCI runtime backend (Podman default, Docker optional)
    # The runtime can be changed via host.json runtime.kind after init
    apt-get update
    apt-get install -y \
        podman \
        uidmap \
        slirp4netns \
        fuse-overlayfs \
        ca-certificates \
        curl \
        openssl \
        ufw \
        loginctl \
        systemd \
        jq \
        iproute2 \
        iptables \
        net-tools

    success "Packages installed (Podman default; rootless Docker optional via runtime.kind)"
}

# Create deploy user
create_user() {
    log "Creating user '$HOSTCTL_USER'..."

    if id "$HOSTCTL_USER" &>/dev/null; then
        warn "User '$HOSTCTL_USER' already exists"
    else
        useradd -m -s /bin/bash "$HOSTCTL_USER"
        success "User '$HOSTCTL_USER' created"
    fi

    # Add to sudo group for convenience (optional)
    usermod -aG sudo "$HOSTCTL_USER" 2>/dev/null || true

    # Enable linger for systemd --user
    log "Enabling systemd linger for '$HOSTCTL_USER'..."
    loginctl enable-linger "$HOSTCTL_USER"
    success "Linger enabled"
}

# Configure sysctl for unprivileged port 80
configure_sysctl() {
    log "Configuring sysctl for unprivileged port 80..."

    cat > /etc/sysctl.d/99-hostctl.conf <<'EOF'
# hostctl: Allow unprivileged binding to port 80/443
net.ipv4.ip_unprivileged_port_start=80
# hostctl: Increase connection tracking for containers
net.netfilter.nf_conntrack_max=131072
# hostctl: Allow larger socket buffers
net.core.somaxconn=4096
EOF

    sysctl --system >/dev/null
    success "Sysctl configured"
}

# Create swap file
create_swap() {
    log "Creating swap file..."

    # Check if swap already exists
    if swapon --show | grep -q "/swapfile"; then
        warn "Swap file already exists"
        return
    fi

    # Create 2GB swap file
    local swap_size_gb=2
    fallocate -l "${swap_size_gb}G" /swapfile
    chmod 600 /swapfile
    mkswap /swapfile
    swapon /swapfile

    # Add to fstab if not present
    if ! grep -q "/swapfile" /etc/fstab; then
        echo "/swapfile none swap sw 0 0" >> /etc/fstab
    fi

    # Set swappiness
    echo 10 > /proc/sys/vm/swappiness
    echo "vm.swappiness=10" >> /etc/sysctl.d/99-hostctl.conf
    sysctl -p /etc/sysctl.d/99-hostctl.conf >/dev/null

    success "Swap file created (${swap_size_gb}GB)"
}

# Configure journald
configure_journald() {
    log "Configuring journald..."

    mkdir -p /etc/systemd/journald.conf.d
    cat > /etc/systemd/journald.conf.d/99-hostctl.conf <<'EOF'
# hostctl: Limit journal size
[Journal]
SystemMaxUse=100M
SystemMaxFileSize=20M
MaxRetentionSec=14day
MaxFileSec=1day
ForwardToSyslog=no
EOF

    systemctl restart systemd-journald
    success "Journald configured"
}

# Configure UFW firewall
configure_ufw() {
    log "Configuring UFW firewall..."

    # Reset to defaults
    ufw --force reset

    # Default policies
    ufw default deny incoming
    ufw default allow outgoing

    # Allow SSH (be careful!)
    ufw allow 22/tcp comment "SSH"

    # Allow HTTP/HTTPS for Caddy
    ufw allow 80/tcp comment "HTTP"
    ufw allow 443/tcp comment "HTTPS"

    # Deny database ports
    ufw deny 5432/tcp comment "PostgreSQL"
    ufw deny 3306/tcp comment "MariaDB"

    # Deny Web UI port (only accessible via SSH tunnel)
    ufw deny 9090/tcp comment "hostctl UI"

    # Enable firewall
    ufw --force enable

    success "UFW configured"
}

# Install hostctl binary
install_hostctl() {
    log "Installing hostctl binary..."

    local arch
    arch=$(uname -m)
    case $arch in
        x86_64) arch="x86_64" ;;
        aarch64) arch="aarch64" ;;
        *) fatal "Unsupported architecture: $arch" ;;
    esac

    # Determine download URL
    local download_url
    if [[ "$HOSTCTL_VERSION" == "latest" ]]; then
        download_url="https://github.com/hostctl/hostctl/releases/latest/download/hostctl-${arch}-unknown-linux-gnu.tar.gz"
    else
        download_url="https://github.com/hostctl/hostctl/releases/download/${HOSTCTL_VERSION}/hostctl-${arch}-unknown-linux-gnu.tar.gz"
    fi

    # Create temp directory
    local tmpdir
    tmpdir=$(mktemp -d)
    trap "rm -rf $tmpdir" EXIT

    # Download and extract
    log "Downloading from $download_url..."
    if ! curl -fsSL "$download_url" | tar -xz -C "$tmpdir"; then
        fatal "Failed to download hostctl binary. Check version and architecture."
    fi

    # Install binary
    mkdir -p "$HOSTCTL_ROOT/bin"
    cp "$tmpdir/hostctl" "$HOSTCTL_ROOT/bin/hostctl"
    chmod 755 "$HOSTCTL_ROOT/bin/hostctl"

    # Create symlink in /usr/local/bin for convenience
    ln -sf "$HOSTCTL_ROOT/bin/hostctl" /usr/local/bin/hostctl

    success "hostctl binary installed to $HOSTCTL_ROOT/bin/hostctl"
}

# Setup hostctl directory structure
setup_hostctl() {
    log "Setting up hostctl directory structure..."

    # Create directory as deploy user
    sudo -u "$HOSTCTL_USER" mkdir -p "$HOSTCTL_ROOT"

    # Run hostctl init as deploy user
    log "Running hostctl init..."
    sudo -u "$HOSTCTL_USER" HOSTCTL_ROOT="$HOSTCTL_ROOT" "$HOSTCTL_ROOT/bin/hostctl" init --email "$ACME_EMAIL"

    success "hostctl initialized"
}

# Create systemd user services
create_systemd_services() {
    log "Creating systemd user services..."

    # hostctl-sync.service (periodic reconciliation)
    sudo -u "$HOSTCTL_USER" mkdir -p "/home/$HOSTCTL_USER/.config/systemd/user"

    cat > "/home/$HOSTCTL_USER/.config/systemd/user/hostctl-sync.service" <<'EOF'
[Unit]
Description=hostctl periodic reconciliation
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=%h/hostctl/bin/hostctl sync
Environment=HOSTCTL_ROOT=%h/host
WorkingDirectory=%h/host

[Install]
WantedBy=default.target
EOF

    cat > "/home/$HOSTCTL_USER/.config/systemd/user/hostctl-sync.timer" <<'EOF'
[Unit]
Description=Run hostctl sync every 5 minutes

[Timer]
OnBootSec=1min
OnUnitActiveSec=5min
Persistent=true

[Install]
WantedBy=timers.target
EOF

    # hostctl-ui.socket (socket activation)
    cat > "/home/$HOSTCTL_USER/.config/systemd/user/hostctl-ui.socket" <<'EOF'
[Unit]
Description=hostctl Web UI Socket

[Socket]
ListenStream=127.0.0.1:9090
Accept=no

[Install]
WantedBy=sockets.target
EOF

    cat > "/home/$HOSTCTL_USER/.config/systemd/user/hostctl-ui.service" <<'EOF'
[Unit]
Description=hostctl Web UI
Requires=hostctl-ui.socket
After=hostctl-ui.socket

[Service]
Type=exec
ExecStart=%h/hostctl/bin/hostctl ui serve
Environment=HOSTCTL_ROOT=%h/host
WorkingDirectory=%h/host
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
EOF

    # Reload systemd user daemon
    sudo -u "$HOSTCTL_USER" systemctl --user daemon-reload

    # Enable services
    sudo -u "$HOSTCTL_USER" systemctl --user enable hostctl-sync.timer
    sudo -u "$HOSTCTL_USER" systemctl --user enable hostctl-ui.socket

    success "Systemd user services created"
}

# Final verification
verify_installation() {
    log "Verifying installation..."

    # Check hostctl binary
    if ! sudo -u "$HOSTCTL_USER" "$HOSTCTL_ROOT/bin/hostctl" --version &>/dev/null; then
        fatal "hostctl binary not working"
    fi

    # Check directory structure
    local required_dirs=(
        "@statics"
        "@web-services"
        "@infrastructure/databases"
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
        "@runtime/locks"
        "@units/networks"
        "@units/volumes"
        "@units/services"
        "bin"
    )

    for dir in "${required_dirs[@]}"; do
        if [[ ! -d "$HOSTCTL_ROOT/$dir" ]]; then
            fatal "Missing directory: $HOSTCTL_ROOT/$dir"
        fi
    done

    # Check key files
    if [[ ! -f "$HOSTCTL_ROOT/@config/host.json" ]]; then
        fatal "Missing host.json"
    fi

    if [[ ! -f "$HOSTCTL_ROOT/@config/Caddyfile" ]]; then
        fatal "Missing Caddyfile"
    fi

    if [[ ! -f "$HOSTCTL_ROOT/@networks/public-web.json" ]]; then
        fatal "Missing public-web network"
    fi

    # Run doctor
    log "Running hostctl doctor..."
    if ! sudo -u "$HOSTCTL_USER" HOSTCTL_ROOT="$HOSTCTL_ROOT" "$HOSTCTL_ROOT/bin/hostctl" doctor; then
        warn "Some doctor checks failed (see output above)"
    fi

    success "Installation verified"
}

# Main function
main() {
    echo -e "${BLUE}"
    cat <<'EOF'
╔══════════════════════════════════════════════════════════════╗
║                  hostctl VPS Bootstrap                        ║
║         Lightweight PaaS for 1 vCPU / 1 GB RAM VPS            ║
╚══════════════════════════════════════════════════════════════╝
EOF
    echo -e "${NC}"

    # Validate required parameters
    if [[ -z "$ACME_EMAIL" ]]; then
        fatal "ACME email is required. Use --email or set EMAIL environment variable."
    fi

    # Run steps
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
    echo -e "${GREEN}═══════════════════════════════════════════════════════════════${NC}"
    echo -e "${GREEN}  hostctl installation complete!${NC}"
    echo -e "${GREEN}═══════════════════════════════════════════════════════════════${NC}"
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
    echo "  ACME Email: $ACME_EMAIL"
}

main "$@"