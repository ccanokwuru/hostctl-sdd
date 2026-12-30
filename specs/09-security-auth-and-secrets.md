# SPEC-09: Security, Authentication, CSRF & Secrets Handling

- **Status**: Normative
- **Constitution Refs**: `CONST-08`, `CONST-09`, `CONST-10`, `CONST-12`, `CONST-14`

---

## 1. Admin Authentication (`@config/auth/users.json`)

- **SPEC-09.R1**: Passwords MUST be hashed with **Argon2id** (`argon2` crate, OWASP recommended params: `m=19456`, `t=2`, `p=1`).
- **SPEC-09.R2**: If no admin user exists yet, the Web UI exposes a one-time `GET/POST /setup` page (Argon2id username/password creation, CSRF protected) that creates the first admin account and is permanently disabled once any user exists; `hostctl ui password` via SSH remains supported. In addition, when `hostctl ui serve` starts with no users, it MAY bootstrap the first admin from `HOSTCTL_ADMIN_USER` (default `admin`) and `HOSTCTL_ADMIN_PASSWORD` — never ship a default password! If neither path is used, `hostctl ui serve` displays a setup banner.
- **SPEC-09.R3 — Session Cookies**:
  - Signed/authenticated opaque or HMAC-SHA256 session token (secret key persisted in `@config/auth/session.key`, `0600`, auto-generated via `OsRng`).
  - Cookie attributes: `HttpOnly; SameSite=Lax; Path=/` plus `Secure` when `X-Forwarded-Proto: https` or `publicExposure.enabled == true`.
  - Default TTL: `12 hours` (configurable).
- **SPEC-09.R4 — Login Brute-Force Protection**: In-memory per-IP sliding window rate limiter: max `5` failed attempts per `60s`, then `429 Too Many Requests` with exponential cooldown (`60s`, `120s`, `300s`).

---

## 2. CSRF & Content Security Policy

- **SPEC-09.R5**: All Web UI state-changing requests (`POST`, `PUT`, `DELETE`) authenticated via session cookie MUST validate a CSRF token (via `X-CSRF-Token` header automatically injected by HTMX `hx-headers` or hidden `_csrf` form field).
- **SPEC-09.R6**: Bearer-token API calls (`/api/v1/deploy/*`) bypass CSRF cookies because they do not use ambient cookie auth.
- **SPEC-09.R7**: Every HTML response MUST set strict security headers:
  - `Content-Security-Policy: default-src 'self'; script-src 'self' 'unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'` (Note: `'unsafe-eval'` scoped only if Alpine standard build requires it, OR prefer Alpine CSP build (`@alpinejs/csp`) so `script-src 'self'` works with zero `'unsafe-eval'`!). **Mandate Alpine CSP build in Phase 5.**
  - `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`.

---

## 3. Scoped CI/CD Deploy Tokens (`@config/auth/tokens.json`)

- **SPEC-09.R8**: Tokens follow format `hctl_<24_char_id>_<32_byte_random_base64url>`. Only the `id`, `label`, `scopes` (`["*"]` or `["app", "api"]`), `sha256(token)`, `createdAt`, and `lastUsedAt` are stored in `@config/auth/tokens.json` (`0600`).
- **SPEC-09.R9**: Verification uses constant-time comparison (`subtle::ConstantTimeEq`).
- **SPEC-09.R10**: A token scoped to `["app"]` attempting `POST /api/v1/deploy/api` MUST receive `403 Forbidden`.

---

## 4. Archive Upload Safety (Static Deploys)

- **SPEC-09.R11**: When extracting `.tar.gz` or `.zip` uploads for `@statics/<name>`:
  - Enforce max upload size (default `50 MB`, configurable in `host.json`).
  - Reject any archive entry containing `..` path traversal, absolute paths `/...`, device nodes, FIFOs, or symlinks pointing outside the staging directory (**Zip Slip / Tar Slip protection**).

---

## 5. Secrets & `.env` Hygiene

- **SPEC-09.R12**: All `deployment.env`, `host.json` (which may contain deployment/CI setup credentials), `users.json`, `tokens.json`, and `session.key` files MUST be written with Unix mode `0600` (`umask` safe creation).
- **SPEC-09.R13**: Web UI `.env` editor masks values by default and transmits updated secrets only over HTTPS (when public) or SSH-tunneled `127.0.0.1`.
- **SPEC-09.R14**: Audit log (`@runtime/audit.log` JSONL, rotated) records timestamp, actor (`cli` / `ui:<user>` / `token:<label>`), action, target, and outcome — **never** logging secret values or tokens.
- **SPEC-09.R15**: Deployment/CI setup secrets (`host.json` `setup.deployToken` and `setup.sshKey`) MUST be masked in the Web UI (`GET /settings` never renders their values) and must only be replaced via `POST /settings/setup`; environment-bootstrapped admin passwords are never logged.
