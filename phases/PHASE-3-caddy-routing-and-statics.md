# Phase 3: Safe Caddy Route Compiler & Atomic Static Deployments

- **Specs**: `SPEC-04`, `SPEC-07` (`routes *`, static `deploy`/`rollback`), `SPEC-10` (static layout)
- **ADRs**: `ADR-005`, `ADR-007`
- **Entry Criteria**: Phase 2 Verification Gate passed.

## Tasks
- [ ] Define `CaddyCli` trait (`validate`, `reload`) with real `<runtime> exec hostctl-caddy` (configured OCI runtime) and mock test implementation.
- [ ] Implement `routing::compiler` transforming enabled `StaticApp` and `WebService` manifests (plus opt-in UI admin block) into deterministic `routes.caddy` (apex/`wwwRedirect`, `subpaths` with `handle`/`handle_path`, SPA `try_files`, safe headers, WebSocket proxy, `flush_interval -1` for SSE).
- [ ] Implement atomic staging, `caddy validate`, `routes.caddy.bak` backup, atomic `rename`, `caddy reload`, and automatic restore on reload failure (`SPEC-04.R8`).
- [ ] Implement static release deployer (`hostctl deploy <app> --from <dir|tar.gz>`): Tar/Zip Slip path validation (`SPEC-09.R11`), extract to `releases/<ts>-<id>`, atomic `current` symlink flip, retention pruning, and `hostctl rollback <app>`.
- [ ] Implement `hostctl routes show|validate|reload`.

## Verification Gate
- Golden-file tests for `routes.caddy` covering SPA + `/api/*` subpath, `wwwRedirect`, multi-domain, private service omission, and public UI block.
- Validation-failure test proves live `routes.caddy` remains untouched when `caddy validate` fails (exit code `7`).
- Zip/Tar Slip security unit tests reject `../` and escaping symlinks.
