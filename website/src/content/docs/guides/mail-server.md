---
title: Mail server
description: Install and run a single lightweight UwUMail server with bounded config, fixed mail ports, and Caddy-proxied web endpoints.
---

`hostctl` can run a lightweight mail server based on UwUMail under
`@infrastructure/mail/<name>/`. The preview supports installing and listing mail servers, rendering
a bounded `config.toml`, generating a hardened systemd user unit, and compiling Caddy routes for
the web/JMAP hostname and autoconfiguration hostnames.

## Preview status

- Implemented CLI: `hostctl mail install <NAME>` and `hostctl mail list`. There are no `mail
  remove`, `mail start`, or `mail stop` CLI subcommands in the preview.
- Only one enabled mail server is allowed per host because the mail listener ports are fixed
  (`25/465/587/993`, plus `4190` when ManageSieve is enabled). Installing a second enabled server
  fails with
  `Mail server '<name>' conflicts with enabled mail server '<other>' (fixed ports 25/465/587/993;
  SPEC-02.R10)`.
- `mail install` stages and starts the mail unit, but it is the operator's job to configure DNS,
  PTR, firewall rules, and certificates as described below.

## Manifest

Installing creates or updates `/opt/host/@infrastructure/mail/<name>/app.json`:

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

| Field | Required | Default | Notes |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | `1` |
| `name` | yes | — | `^[a-z][a-z0-9-]{0,31}$`; reserved `caddy`, `hostctl`, `hostctl-ui`, `localhost`, `all` rejected; must match directory name |
| `type` | yes | — | `"mail"` |
| `engine` | yes | — | `"uwumail"` |
| `enabled` | yes | — | Controls discovery/routing and port-conflict checks |
| `hostname` | yes | — | Non-wildcard public FQDN for web/JMAP and mail-port certificate; must not appear in `domains` |
| `domains` | yes | — | At least 1 unique non-wildcard FQDN; hosted mail domains |
| `image` | no | `ghcr.io/minifyx/uwumail-server:latest` | 3–512 chars |
| `proxyPort` | no | `8080` | Must not be `25`, `465`, `587`, `993`, or `4190` |
| `networks` | no | `["public-web"]` | Non-empty; every referenced network must exist and be enabled |
| `resources.memory` | no | `512m` | Bounded pattern |
| `resources.cpus` | no | `0.5` | 0.05–4.0 |
| `managesieve` | no | `true` | When false, port `4190` is not published and `listen.managesieve` is `""` |
| `tlsMode` | no | `"acme"` | `"acme"` or `"self-signed"` |
| `trustedProxies` | no | `[]` | Bare IP addresses or CIDRs only (never hostnames) |
| `envFile` | no | `"deployment.env"` | Relative filename without `..` |

## Installing

```bash
hostctl mail install mail \
  --hostname mail.example.com \
  --domain example.com \
  --domain example.org
```

Reinstall/update example:

```bash
hostctl mail install mail \
  --hostname mail.example.com \
  --domain example.com \
  --tls-mode acme \
  --no-managesieve \
  --image ghcr.io/minifyx/uwumail-server:latest
```

Options:

- `--hostname <FQDN>` — required on first install.
- `--domain <DOMAIN>` — repeatable; at least one required on first install.
- `--image <IMAGE>` — override the template image.
- `--tls-mode acme|self-signed`.
- `--no-managesieve` — disable port `4190`.
- `--trusted-proxy <IP_OR_CIDR>` — repeatable; for proxies in front of the mail server. Never set
  this to a broad bridge subnet: Caddy on `public-web` has no fixed address, and trusting the whole
  bridge would allow spoofed `X-Forwarded-For` headers.
- `--dry-run` performs no mutations and invokes no runtime commands.
- `--json` returns `{name, engine, hostname, domains, image, manifestPath, configPath, envPath,
  unitPath, unit, dryRun}`.

On reinstall, existing manifest values are merged with the supplied flags, so you can update one
setting at a time.

What `mail install` does:

1. Validates the manifest and the single-enabled-mail-server rule before writing.
2. Ensures the `public-web` network manifest exists, then pulls the image.
3. Writes or updates `app.json`, renders `config.toml`, creates `@data/mail/<name>/`, and creates an
   empty `0600` env file (`@infrastructure/mail/<name>/deployment.env`) when missing.
4. Stages the `public-web` network unit and `hostctl-mail-<name>.service` under `@units/`, writes
   them into the systemd user directory, runs `daemon-reload`, and starts the mail unit.
5. Prints the stale hints `hostctl sync` and `<runtime> logs -f hostctl-mail-<name>`; use the
   grouped commands (`hostctl system sync`, `journalctl --user -u hostctl-mail-<name> -f`, or the
   runtime's own logs).

## Rendered `config.toml`

`@infrastructure/mail/<name>/config.toml` is rendered only from bounded manifest fields plus
`host.acmeEmail` and `host.acmeStaging`:

```toml
hostname = "mail.example.com"
data_dir = "/data"

[listen]
smtp = "[::]:25"
submission = "[::]:587"
submissions = "[::]:465"
imaps = "[::]:993"
managesieve = "[::]:4190"   # "" when --no-managesieve
http = ""
https = ""
proxy = "[::]:8080"

[tls]
mode = "acme"
acme_email = "admin@example.com"
# acme_directory = "https://acme-staging-v02.api.letsencrypt.org/directory"
# ^ only present when host.acmeStaging is true

[http]
trusted_proxies = []
```

- UwUMail's own `http`/`https` listeners are always disabled; Caddy terminates TLS and proxies to
  the plain `proxy` listener on `[::]:proxyPort`.
- Listener values are fixed. There is no field that injects arbitrary TOML.
- Hosted mail domains are added inside UwUMail's setup assistant or CLI; hostctl's `domains` field
  only declares routing for `mta-sts`, `autoconfig`, and `autodiscover` hostnames.

## Unit

`hostctl-mail-<name>.service` runs the configured OCI runtime directly with a hardened container:

```ini
# Managed by hostctl - DO NOT EDIT
# hostctl-sha256: <hash>
[Unit]
Description=hostctl mail server mail
Wants=hostctl-net-public-web.service
After=hostctl-net-public-web.service

[Service]
ExecStartPre=podman pull ghcr.io/minifyx/uwumail-server:latest
ExecStart=podman run --name hostctl-mail-mail \
  --network hostctl-net-public-web --network-alias mail \
  -p 0.0.0.0:25:25 -p 0.0.0.0:587:587 -p 0.0.0.0:465:465 -p 0.0.0.0:993:993 \
  -p 0.0.0.0:4190:4190 \
  --env-file /opt/host/@infrastructure/mail/mail/deployment.env \
  -v /opt/host/@infrastructure/mail/mail/config.toml:/config/config.toml:ro,Z \
  -v /opt/host/@data/mail/mail:/data:Z \
  --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges \
  --sysctl net.ipv4.ip_unprivileged_port_start=0 \
  --memory 512m --cpus 0.5 \
  ghcr.io/minifyx/uwumail-server:latest --config /config/config.toml serve
ExecStop=-podman stop --time 30 hostctl-mail-mail
ExecStopPost=-podman rm -f hostctl-mail-mail
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
```

## Routing

For an enabled mail server, the Caddy compiler emits one site block per mail server listing:

- `hostname`
- `mta-sts.<domain>` for every declared domain
- `autoconfig.<domain>` for every declared domain
- `autodiscover.<domain>` for every declared domain

All of these proxy to `<name>:<proxyPort>` (the service's network alias on `public-web`). The
derived hostnames participate in normal domain collision validation, so a static app or service
claiming `mta-sts.example.com` conflicts with the mail server. Ensure DNS points the hostname and
derived names at the server, then run `hostctl system sync` (or reload routes from the UI) to apply
the compiled Caddyfile.

`hostctl mail list` displays discovered servers with columns
`NAME ENABLED HOSTNAME ENGINE DOMAINS`, or `No mail servers found under @infrastructure/mail/.`
when none exist. `--json` returns the manifests.

## Host prerequisites and firewall

- Rootless mail requires `net.ipv4.ip_unprivileged_port_start` to be **25 or lower** (`<= 25`).
  `hostctl system doctor` checks this value and verifies the firewall rules for the mail ports.
- UFW must allow `22/tcp`, `80/tcp`, `443/tcp`, `25/tcp`, `465/tcp`, `587/tcp`, `993/tcp`, and
  optionally `4190/tcp` (ManageSieve), while keeping `5432`, `3306`, and `9090` denied.
- Open the same inbound TCP ports (and outbound `25` for delivery) in your VPS provider firewall.
- Configure DNS PTR/rDNS and publish `MX`, `SPF`, `DKIM`, `DMARC`, `MTA-STS`/TXT, and
  `SRV`/autoconfig records as shown by UwUMail's setup assistant.
- Terminating TLS requires either reachable ACME validation paths or `tlsMode: "self-signed"` for
  testing. Use `hostctl system sync` after changing host ACME email or staging settings.

## Backups

Back up `@data/mail/<name>/` while the container is stopped to keep UwUMail's SQLite data
consistent. Stop the unit, archive the directory, then start it again:

```bash
systemctl --user stop hostctl-mail-mail.service
tar -C /opt/host/@data/mail -czf /root/mail-backup-$(date +%F).tar.gz mail
systemctl --user start hostctl-mail-mail.service
```

The tar command above is an ordinary host operation; hostctl itself does not execute scripts from
`@statics` or `@web-services`.
