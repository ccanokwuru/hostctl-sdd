# ADR-003: Server-Rendered HTML + HTMX + Alpine.js Over a Separate JS SPA

- **Status**: Accepted
- **Date**: 2026-12-10
- **Context**: Embedding a React/Vite SPA inside `hostctl` requires maintaining a Node/pnpm build pipeline just to compile the control plane UI, adds bundle bloat, and duplicates API validation logic.
- **Decision**: Render the Web UI server-side in Rust (`askama` compile-time checked HTML templates) enhanced with embedded **HTMX** (partial swaps, forms, SSE log streaming) and **Alpine.js** (client-side modals, confirmations, tabs, secret reveal toggles) plus a minimal single CSS stylesheet.
- **Consequences**:
  - **Positive**: Zero Node.js/npm build step; compile-time template verification; tiny embedded assets (< 150 KB gzipped total); instant first-paint; native server-side CSRF and validation error rendering.
  - **Negative**: Less suited for heavy client-side canvas/graphing widgets.
  - **Mitigation**: Resource gauges and container tables render cleanly with lightweight inline SVG/HTML bars updated via HTMX polling (`hx-trigger="every 5s"`) or SSE.
