# ADR-008: First-Class Lightweight Mail Servers (UwUMail)

- **Status**: Accepted
- **Date**: 2026-12-29
- **Context**: Small hostctl VPS instances need self-hosted mail without a second control plane or a heavyweight multi-container stack. Writing SMTP/IMAP/ACME/DKIM/DMARC from scratch is not viable for a 1 vCPU / 1 GB RAM footprint.
- **Decision**: Integrate **UwUMail Server** (`ghcr.io/minifyx/uwumail-server:latest`) as a first-class `type: "mail"`, `engine: "uwumail"` workload under `@infrastructure/mail/<name>/app.json` (`SPEC-12`). hostctl renders a minimal read-only `config.toml`, mounts SQLite data at `@data/mail/<name>:/data`, publishes the fixed mail ports (25, 587, 465, 993 and optionally 4190), and exposes the server hostname plus `mta-sts.`, `autoconfig.` and `autodiscover.` routes through Caddy on `public-web`.
- **Alternatives considered**:
  - **Stalwart**: capable Rust mail server, but larger default memory footprint and API/admin model better suited to a dedicated stack.
  - **RustPost**: PostgreSQL 17 dependency and alpha maturity.
  - **epistle**: PostgreSQL dependency and early maturity.
  - **Writing a new server**: SMTP/IMAP/JMAP/ACME/anti-spam/deliverability complexity is far beyond hostctl's control-plane scope.
- **Consequences**:
  - **Positive**: Single Rust OCI container with SQLite storage, one-command install via `hostctl mail install`, deterministic config/unit/routes, no Node.js or daemon footprint.
  - **Negative**: Mail needs host-level prerequisites (unprivileged port start <= 25, provider firewall/NAT for TCP 25/465/587/993 and outbound 25, PTR/rDNS, SPF/DKIM/DMARC/MTA-STS/SRV DNS records). UwUMail's Caddy address is not stable on `public-web`, so `trustedProxies` is opt-in and never auto-populated from a spoofable bridge subnet.
  - **Mitigation**: `hostctl doctor` and `install-vps.sh` check sysctl/UFW, docs spell out DNS/PTR and provider firewall requirements, default resources are 512m/0.5 CPU, and only one enabled mail server per host is allowed because mail ports are fixed host ports.
