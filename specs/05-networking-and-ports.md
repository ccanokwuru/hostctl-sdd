# SPEC-05: Named OCI Networks & Optional Port Management

- **Status**: Normative
- **Schema Refs**: `schemas/network.schema.json`, `schemas/ports.schema.json`
- **Constitution Refs**: `CONST-06`, `CONST-12`

---

## 1. Default Network Topology

`hostctl init` creates three standard `@networks/*.json` manifests:

| Network | `internal` | Purpose | Typical Members |
| :--- | :---: | :--- | :--- |
| `public-web` | `false` | Internet-facing edge proxy & HTTP services | `caddy`, `api`, `auth` |
| `database` | `true` | Isolated DB traffic (no internet egress/ingress) | `postgres`, `mariadb`, `api`, `billing` |
| `internal` | `true` | Private service-to-service communication | `api`, `auth`, `worker` |

- **SPEC-05.R1**: Custom networks MAY be created via `hostctl network create <name> [--internal]`.
- **SPEC-05.R2**: Network names MUST match `^[a-z][a-z0-9-]{0,31}$`.

---

## 2. Membership & Dependency Safety

- **SPEC-05.R3**: Application and database manifests declare networks; `NetworkManager` computes membership dynamically during `scan`/`sync`.
- **SPEC-05.R4**: `hostctl network remove <name>` MUST refuse removal (exit code `3` / HTTP `409`) if any `WebService`, `DatabaseEngine`, or `MailServer` (even disabled, unless `--force`) still references `<name>` in its manifest.
- **SPEC-05.R5**: `hostctl network sync` reconciles generated `hostctl-net-<name>.service` units against `@networks/*.json`, creating missing runtime networks (namespaced `hostctl-net-<name>` for both Podman and Docker) and removing orphaned `hostctl`-managed networks with zero remaining references.

---

## 3. Optional Host Port Allocator (`@runtime/ports.json`)

- **SPEC-05.R6**: By default (`publishHostPort: false`), web services DO NOT bind any host port. Caddy reaches them via OCI bridge network DNS (`<alias>:<internalPort>`) on the configured runtime's built-in bridge network (Podman Netavark/aardvark-dns or Docker embedded DNS).
- **SPEC-05.R7**: When a service sets `publishHostPort: true`, `PortAllocator` assigns an unused port in `31000..=31999`, skipping `reserved` ports (`[22, 80, 443, 5432, 3306, 9090]` + `host.ui.listen` port) and persisting the mapping in `@runtime/ports.json`:

```json
{
  "schemaVersion": 1,
  "rangeStart": 31000,
  "rangeEnd": 31999,
  "reserved": [22, 80, 443, 3306, 5432, 9090],
  "allocations": {
    "webhook-tcp": 31000
  }
}
```

- **SPEC-05.R8**: Allocations are stable across restarts/redeploys and only released on `hostctl remove <svc>` or when `publishHostPort` changes back to `false`.
- **SPEC-05.R9**: Docker/Podman fixed mail host ports are `25`, `587`, `465`, `993` and optionally `4190` (ManageSieve), always bound explicitly on `0.0.0.0` per `SPEC-12`; they are not managed by `PortAllocator` and only one enabled `MailServer` is allowed (`SPEC-02.R10`).
