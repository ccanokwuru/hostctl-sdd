# OCI-agnostic image for hostctl (CLI + embedded Web UI).
#
# Builds with Docker, Podman, Buildah, nerdctl, Kaniko, etc. — no BuildKit-only
# syntax directives, heredocs, or cache mounts. Base images are fully qualified
# so short-name resolution policies never prompt or fail.
#
#   docker build -t hostctl:local .
#   podman build -t hostctl:local .
#
# Run the Web UI (publishes 127.0.0.1:9090 only; first boot runs `hostctl system init`):
#   docker run --rm -p 127.0.0.1:9090:9090 -v hostctl-data:/opt/host hostctl:local
#   podman run --rm -p 127.0.0.1:9090:9090 -v hostctl-data:/opt/host hostctl:local
#
# Run any CLI subcommand instead of the Web UI:
#   docker run --rm -v hostctl-data:/opt/host hostctl:local doctor --json

ARG RUST_IMAGE=docker.io/library/rust:1-bookworm
ARG RUNTIME_IMAGE=docker.io/library/debian:bookworm-slim

FROM ${RUST_IMAGE} AS builder
WORKDIR /build

# Cargo.toml only: the crate has no build.rs and embeds templates/assets at
# compile time. Cargo.lock is intentionally not required (it is gitignored in
# this repository); the generated binary is self-contained.
COPY Cargo.toml ./
COPY src ./src
COPY templates ./templates
COPY assets ./assets

# Release profile already strips symbols (see Cargo.toml [profile.release]).
RUN cargo build --release --bin hostctl

FROM ${RUNTIME_IMAGE}

ARG VERSION=dev
ARG REVISION=unknown
LABEL org.opencontainers.image.title="hostctl" \
      org.opencontainers.image.description="Lightweight VPS management CLI + socket-activated Web UI for rootless OCI runtimes" \
      org.opencontainers.image.source="https://github.com/ccanokwuru/hostctl-sdd" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"

ENV HOSTCTL_ROOT=/opt/host \
    HOME=/home/hostctl \
    RUST_LOG=hostctl=info \
    HOSTCTL_UI_PORT=9090 \
    HOSTCTL_UI_INTERNAL_PORT=9091 \
    HOSTCTL_UI_IDLE_TIMEOUT=0

# curl: health probe + entrypoint readiness check.
# socat: forwards the published port to hostctl's loopback-only listener.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl socat \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o 10001 -g 10001 -m 0750 /opt/host /home/hostctl

COPY --from=builder /build/target/release/hostctl /usr/local/bin/hostctl
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN chmod 0755 /usr/local/bin/hostctl /usr/local/bin/docker-entrypoint.sh

# Numeric user works across Docker, Podman (including userns remapping), and
# buildah without depending on /etc/passwd entries.
USER 10001:10001
WORKDIR /opt/host

VOLUME ["/opt/host"]
EXPOSE 9090
STOPSIGNAL SIGTERM

HEALTHCHECK --interval=30s --timeout=3s --start-period=10s --retries=3 \
    CMD curl -fsS "http://127.0.0.1:${HOSTCTL_UI_PORT:-9090}/api/v1/health" || exit 1

ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
