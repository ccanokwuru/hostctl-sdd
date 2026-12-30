<p align="center">
  <img src="public/logo.svg" alt="hostctl logo" width="84" height="84" />
</p>

# hostctl website

Documentation, landing page, and blog for `hostctl`, built with
[Astro](https://astro.build/) and [Starlight](https://starlight.astro.build/).

The site is static output: a custom landing page at `/`, Starlight docs at `/docs/*`, a small blog
at `/blog/*`, RSS at `/rss.xml`, `robots.txt`, a sitemap, and a custom `404` page.

## Requirements

- Node.js `>= 22.23.4`
- pnpm `12` (the repo pins `packageManager: pnpm@12.15.0`)

Use **pnpm**, not npm. The project uses a `pnpm-workspace.yaml` with `onlyBuiltDependencies` for
`sharp` because pnpm 12 ignores package-level pnpm configuration.

## Commands

Run all commands from `website/`:

```sh
pnpm install          # install dependencies
pnpm dev              # local dev server with HMR
pnpm check            # astro check (TypeScript + Astro diagnostics)
pnpm build            # production build to dist/
pnpm preview          # serve the production build locally
pnpm og               # regenerate public/og.png (1200x630) via sharp
pnpm icons            # regenerate PNG app icons from src/assets/logo.svg
```

## Content guidelines

- Document only behavior verified in `specs/`, `schemas/`, `adr/`, and the current implementation.
  Do not invent CLI flags, manifest fields, HTTP endpoints, or runtime behavior.
- `hostctl` is in **v0.1 preview**. Clearly mark preview limitations and stubs, and do not present
  `scripts/install-vps.sh` or published release artifacts as fully ready.
- Use the grouped CLI (`hostctl system sync`, `hostctl apps deploy`, ...) in examples. Where the
  implementation prints stale ungrouped hints or reference workflows use old command names, call out
  the discrepancy instead of repeating it as current behavior.
- Docs live under `src/content/docs/` as a flattened collection using
  `docsLoader({ generateId })` in `src/content.config.ts`. Page URLs remain `/docs/<path>/`.
- When adding or moving docs, update the sidebar in `astro.config.mjs`. Sidebar `slug` values must
  match the generated doc IDs (`docs/...`).

## Structure

```text
website/
├── astro.config.mjs         # Astro + Starlight config and sidebar
├── scripts/generate-og.mjs  # renders public/og.png from an SVG via sharp
├── public/                  # static files (logo, icons, manifest, generated og.png)
└── src/
    ├── consts.ts            # site URL, GitHub link, title, description, version label
    ├── content.config.ts    # docs + blog collections
    ├── content/docs/        # Starlight docs pages (URL: /docs/...)
    ├── content/blog/        # blog posts (URL: /blog/...)
    ├── components/          # shared and Starlight component overrides
    ├── layouts/             # BaseLayout with SEO/OG/JSON-LD
    ├── pages/               # landing page, blog, RSS, robots, 404
    └── styles/              # global, landing, and Starlight theme CSS
```

## Brand tokens

- Background: deep navy `#070b14`
- Accents: mint `#5ee6b0`, cyan `#63c5ff`
- Fonts: Manrope (variable) and JetBrains Mono (variable) via `@fontsource-variable/*`
- Logo: `src/assets/logo.svg` (also copied to `public/logo.svg` for metadata and README use)
- Theme: dark by default, follows the system preference until toggled; the landing/blog toggle and
  Starlight theme switcher share the `starlight-theme` localStorage key

## Open Graph image

`public/og.png` is committed and referenced by `src/consts.ts` (`ogImage: '/og.png'`). After
changing the tagline or branding, run `pnpm og` to regenerate it.
