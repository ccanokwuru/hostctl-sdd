# SPEC-12: Lightweight Mail Servers (UwUMail)

- **Status**: Normative
- **Schema Refs**: `schemas/mail-server.schema.json`, `schemas/registry.schema.json`
- **Constitution Refs**: `CONST-01`, `CONST-04`, `CONST-06`, `CONST-08`, `CONST-09`, `CONST-10`, `CONST-11`, `CONST-12`
- **ADR**: `ADR-008`

---

## 1. Manifest (`@infrastructure/mail/<name>/app.json`)

```json
{
  "schemaVersion": 1,
  "name": "mail",
  "type": "mail",
  "engine": "uwumail",
  "enabled": true,
  "hostname": "mail.example.com",
  "domains": ["example.com", "example.org"],
  "image": "ghcr.io/minifyx/uwumail-server:latest",
  "proxyPort": 8080,
  "networks": ["public-web"],
  "resources": { "memory": "512m", "cpus": 0.5 },
  "managesieve": true,
  "tlsMode": "acme",
  "trustedProxies": [],
  "envFile": "deployment.env"
}
```

- **SPEC-12.R1**: `type` MUST be `"mail"`; the only supported `engine` is `"uwumail"`. The directory name under `@infrastructure/mail/<dir>` MUST equal `name`.
- **SPEC-12.R2**: `hostname` MUST be a non-wildcard public FQDN used for web/JMAP and the mail-port certificate. `domains` MUST contain at least 1 unique non-wildcard mail domain and MUST NOT contain `hostname`.
- **SPEC-12.R3**: `image` defaults to `ghcr.io/minifyx/uwumail-server:latest` (3..=512 chars). `proxyPort` defaults to `8080` and MUST NOT collide with fixed mail ports `25`, `465`, `587`, `993`, `4190`.
- **SPEC-12.R4**: `networks` defaults to `["public-web"]` and every entry MUST exist and be enabled (`SPEC-02.R6`). At least one network is required. `resources.memory` defaults to `"512m"` and `resources.cpus` to `0.5` (`0.05..=4.0`).
- **SPEC-12.R5**: `managesieve` defaults to `true` (publish TCP `4190`; when false, `listen.managesieve = ""` and the port is not published). `tlsMode` is `"acme"` (default) or `"self-signed"`. `trustedProxies` defaults to `[]`; entries MUST be bare IP addresses or CIDRs (never hostnames) because UwUMail trusts forwarded headers from these peers. `envFile` defaults to `"deployment.env"` and MUST be a relative filename without `..`.
- **SPEC-12.R6**: Because mail ports are fixed host ports, at most ONE enabled mail server is allowed per host (`SPEC-02.R10`).

---

## 2. Rendered Configuration (`config.toml`)

`hostctl mail install` renders `@infrastructure/mail/<name>/config.toml` from the manifest plus `host.acmeEmail` / `host.acmeStaging`:

```toml
hostname = "mail.example.com"
data_dir = "/data"

[listen]
smtp = "[::]:25"
submission = "[::]:587"
submissions = "[::]:465"
imaps = "[::]:993"
managesieve = "[::]:4190" # or ""
http = ""
https = ""
proxy = "[::]:8080"

[tls]
mode = "acme" # or "self-signed"
acme_email = "admin@example.com"
# acme_directory only when host.acmeStaging == true:
# acme_directory = "https://acme-staging-v02.api.letsencrypt.org/directory"

[http]
trusted_proxies = []
```

- **SPEC-12.R7**: UwUMail's own `http`/`https` listeners MUST be disabled; Caddy forwards the web hostname and ACME HTTP-01 challenges to the plain `proxy` listener on `[::]:proxyPort`. Never proxy to UwUMail port 80.
- **SPEC-12.R8**: Mail listener values are fixed (`25/587/465/993` plus optional `4190`); no manifest may inject arbitrary TOML. `config.toml` is mounted read-only at `/config/config.toml` and passed via `--config /config/config.toml serve`.
- **SPEC-12.R9**: Hosted domains are managed inside UwUMail (setup assistant/CLI); hostctl's `domains` only declares routing (`mta-sts`, `autoconfig`, `autodiscover`) and DNS guidance.

---

## 3. Unit, Install & Routing

- **SPEC-12.R10**: `hostctl mail install <name> --hostname <fqdn> --domain <domain>...` validates up front, pulls the image, writes the manifest, `config.toml`, an empty `0600` env file when missing and `@data/mail/<name>`, stages/installs `hostctl-mail-<name>.service` into `@units/mail/` and `~/.config/systemd/user/`, ensures `public-web` network, then runs `daemon-reload` + `start`. `--dry-run` mutates nothing and invokes no runtime.
- **SPEC-12.R11**: Unit template (runtime-agnostic, explicit args per `CONST-10`, hardening per `CONST-12`):

```ini
# Managed by hostctl - DO NOT EDIT
# hostctl-sha256: <sha256>
[Unit]
Description=hostctl mail server <name>
Wants=hostctl-net-public-web.service
After=hostctl-net-public-web.service

[Service]
ExecStartPre=<runtime> pull <image>
ExecStart=<runtime> run --name hostctl-mail-<name> \
  --network hostctl-net-public-web --network-alias <name> \
  -p 0.0.0.0:25:25 -p 0.0.0.0:587:587 -p 0.0.0.0:465:465 -p 0.0.0.0:993:993 \
  [-p 0.0.0.0:4190:4190] \
  --env-file <HOSTCTL_ROOT>/@infrastructure/mail/<name>/<envFile> \
  -v <HOSTCTL_ROOT>/@infrastructure/mail/<name>/config.toml:/config/config.toml:ro,Z \
  -v <HOSTCTL_ROOT>/@data/mail/<name>:/data:Z \
  --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges \
  --sysctl net.ipv4.ip_unprivileged_port_start=0 \
  --memory <resources.memory> --cpus <resources.cpus> \
  <image> --config /config/config.toml serve
ExecStop=-<runtime> stop --time 30 hostctl-mail-<name>
ExecStopPost=-<runtime> rm -f hostctl-mail-<name>
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
```

- **SPEC-12.R12**: Caddy emits one block per enabled mail server listing `hostname`, `mta-sts.<domain>`, `autoconfig.<domain>` and `autodiscover.<domain>` for every declared domain, sorted deterministically, with `reverse_proxy <name>:<proxyPort>` (alias `<name>` on `public-web`). All derived names participate in domain collision checks (`SPEC-02.R5`).

---

## 4. Host Prerequisites & Operations

- **SPEC-12.R13**: Rootless mail requires `net.ipv4.ip_unprivileged_port_start <= 25`; `install-vps.sh` and `hostctl doctor` MUST use/check `25` instead of `80`. UFW allows `25/tcp`, `465/tcp`, `587/tcp`, `993/tcp` (and optionally `4190/tcp`), while keeping DB/UI ports denied.
- **SPEC-12.R14**: Operators MUST also open those TCP ports in the VPS provider firewall (and outbound 25 to deliver mail), configure PTR/rDNS, and publish DNS `MX`, `SPF`, `DKIM`, `DMARC`, `MTA-STS`/`TXT` and `SRV`/autoconfig records shown by UwUMail's setup assistant. Backup `@data/mail/<name>/` while the container is stopped (SQLite consistency).
- **SPEC-12.R15**: `trustedProxies` is intentionally not auto-populated. Caddy on `public-web` has no fixed address, and auto-trusting the bridge subnet would allow spoofed `X-Forwarded-For`.
