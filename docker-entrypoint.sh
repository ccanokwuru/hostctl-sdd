#!/bin/bash
# OCI-agnostic entrypoint for the hostctl image.
#
#   docker-entrypoint.sh                 -> bootstrap hostctl root (first run) and serve the Web UI
#   docker-entrypoint.sh <hostctl args>  -> exec the hostctl CLI directly
set -euo pipefail

export HOSTCTL_ROOT="${HOSTCTL_ROOT:-/opt/host}"
HOSTCTL_BIN="/usr/local/bin/hostctl"

# Any explicit arguments are passed straight through to the CLI, e.g.
#   docker run --rm hostctl:local doctor --json
#   docker run --rm hostctl:local ui token list
if [ "$#" -gt 0 ]; then
    exec "$HOSTCTL_BIN" "$@"
fi

PUBLIC_PORT="${HOSTCTL_UI_PORT:-9090}"
INTERNAL_PORT="${HOSTCTL_UI_INTERNAL_PORT:-9091}"
IDLE_TIMEOUT="${HOSTCTL_UI_IDLE_TIMEOUT:-0}"
ACME_EMAIL="${HOSTCTL_ACME_EMAIL:-admin@example.com}"

# First run on an empty volume: create the canonical /opt/host layout.
if [ ! -f "${HOSTCTL_ROOT}/@config/host.json" ]; then
    echo "[entrypoint] Initializing hostctl root at ${HOSTCTL_ROOT}" >&2
    "$HOSTCTL_BIN" system init --email "${ACME_EMAIL}"
fi

# SPEC-01.R4 forbids axum from binding 0.0.0.0, so hostctl listens on an
# internal loopback port. socat accepts the container's published port and
# forwards to it, keeping port publishing portable across OCI runtimes (no
# host-network mode required, works identically with Docker and Podman).
"$HOSTCTL_BIN" ui serve \
    --listen "127.0.0.1:${INTERNAL_PORT}" \
    --idle-timeout "${IDLE_TIMEOUT}" &
hostctl_pid=$!

proxy_pid=""
cleanup() {
    trap - TERM INT
    kill "$hostctl_pid" ${proxy_pid:+"$proxy_pid"} 2>/dev/null || true
    wait 2>/dev/null || true
}
trap cleanup TERM INT

# Wait for the backend to answer /api/v1/health before exposing the proxy.
ready=0
for _ in $(seq 1 100); do
    if ! kill -0 "$hostctl_pid" 2>/dev/null; then
        set +e
        wait "$hostctl_pid"
        status=$?
        exit "$status"
    fi
    if curl -fsS "http://127.0.0.1:${INTERNAL_PORT}/api/v1/health" >/dev/null 2>&1; then
        ready=1
        break
    fi
    sleep 0.2
done

if [ "$ready" -ne 1 ]; then
    echo "[entrypoint] hostctl Web UI failed to become healthy on 127.0.0.1:${INTERNAL_PORT}" >&2
    cleanup
    exit 1
fi

socat "TCP-LISTEN:${PUBLIC_PORT},bind=0.0.0.0,reuseaddr,fork" \
    "TCP:127.0.0.1:${INTERNAL_PORT}" &
proxy_pid=$!

set +e
wait -n "$hostctl_pid" "$proxy_pid"
status=$?
set -e

kill "$hostctl_pid" "$proxy_pid" 2>/dev/null || true
wait 2>/dev/null || true
exit "$status"
