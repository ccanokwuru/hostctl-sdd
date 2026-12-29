# Resource Budget & Performance Thresholds (`RESOURCE-BUDGET.md`)

Targets for a **1 vCPU / 1,024 MB RAM / 25 GB SSD** Ubuntu 24.04 VPS (`CONST-01`, `CONST-02`).

---

## 1. Measurable Runtime Ceilings

| Component | Idle RSS | Active Ceiling | Verification Command |
| :--- | :---: | :---: | :--- |
| `hostctl` CLI invocation | `0 MB` | `< 12 MB` RSS, `< 50 ms` startup | `/usr/bin/time -v hostctl status` |
| `hostctl ui serve` (socket-activated) | **`0 MB` (exited)** | **`< 15 MB` RSS** (`MemoryMax=32M`) | `systemctl --user status hostctl-ui.service` |
| Caddy (`caddy:2-alpine`) | `~35–45 MB` | `64 MB` hard limit | `<runtime> stats --no-stream hostctl-caddy` |
| Hono API (`node:22-alpine`) | `~80–120 MB` | `192 MB` hard limit (`--max-old-space-size=160`) | `<runtime> stats --no-stream hostctl-svc-api` |
| PostgreSQL 17 (`postgres:17-alpine`) | `~90–150 MB` | `256 MB` hard limit (`shared_buffers=96MB`) | `<runtime> stats --no-stream hostctl-db-postgres` |
| **Total VPS Used RAM (with 1 API + 1 DB + Caddy + 2 Statics)** | **~460–600 MB** | **< 800 MB steady state** | `free -m` |

---

## 2. Disk & Binary Size Budgets

- Compiled stripped `hostctl` release binary size: **<= 15 MB** (including embedded HTMX, Alpine CSP, CSS, and Askama templates).
- `journald` log cap: **<= 100 MB** (`SystemMaxUse=100M`).
- Swapfile: **1,024–2,048 MB** (`vm.swappiness=10`).
- Warning thresholds in Dashboard & `hostctl doctor`: Disk `>= 80%`, RAM+Swap `>= 85%`.
