# Phase 5: Socket-Activated Web UI, Auth & SSE Console

- **Specs**: `SPEC-08`, `SPEC-09`, `SPEC-07` (`ui *`)
- **ADRs**: `ADR-002`, `ADR-003`
- **Entry Criteria**: Phase 4 Verification Gate passed.

## Tasks
- [ ] Implement `hostctl ui serve` with `SD_LISTEN_FDS` socket activation (`listenfd`) fallback to `127.0.0.1:9090` and idle watchdog (`SPEC-08.R2`).
- [ ] Implement `security::auth` (Argon2id hashing, `users.json`, `session.key` HMAC session cookies, login rate limiter, CSRF token validation, strict CSP headers with `@alpinejs/csp`).
- [ ] Implement `hostctl ui password`, `hostctl ui enable-public`, `hostctl ui disable-public`, and `hostctl-ui.socket`/`hostctl-ui.service` generation.
- [ ] Embed `htmx.min.js`, `@alpinejs/csp.min.js`, and `app.css` via `include_bytes!` with hashed asset URLs.
- [ ] Implement `askama` SSR views & HTMX partials (`SPEC-08` Section 3):
  - Dashboard (RAM/swap/CPU/disk/containers live polling partial)
  - Apps & Statics CRUD + Deploy/Rollback + Masked `.env` Editor
  - SSE Live Logs (`GET /apps/:name/logs/stream` pausing idle watchdog)
  - Caddy Routes preview + Validate & Reload
  - Networks & Databases console (with typed confirmation modals for destructive ops)
  - Settings & Deploy Tokens UI

## Verification Gate
- HTTP integration tests verify unauthenticated redirect/401, Argon2id login, CSRF rejection on missing header, rate limiting (`429`), idle watchdog exit after timeout, and active SSE stream blocking idle shutdown.
- Memory benchmark verifies idle RSS = `0 MB` (exited) and active Web UI RSS `< 15 MB`.
