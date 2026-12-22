# ADR-006: Optional Shared Global Databases with Per-App Isolation

- **Status**: Accepted
- **Date**: 2026-12-10
- **Context**: Running a separate PostgreSQL/MariaDB container per microservice quickly exhausts 1 GB RAM. Conversely, external managed DBs add cost when starting small.
- **Decision**: Support **optional global database engines** (`postgres` 17 and `mariadb` 11.4) under `@infrastructure/databases/`, attached strictly to the internal `database` OCI network (never `public-web`). Each consuming service receives an isolated database and least-privilege user role provisioned via `hostctl db create`.
- **Consequences**:
  - **Positive**: Single ~160 MB PostgreSQL container can safely serve multiple small apps (`api_db`, `auth_db`, `billing_db`) with strict credential isolation and centralized backup/restore.
  - **Negative**: Shared engine means a runaway query in one app can affect another; running both Postgres and MariaDB simultaneously is tight on 1 GB RAM.
  - **Mitigation**: Enforce conservative default DB memory tuning (`shared_buffers=96MB`, `max_connections=20`, `MemoryMax=256M`) and emit a warning when enabling a second DB engine on hosts with < 1.5 GB RAM.
