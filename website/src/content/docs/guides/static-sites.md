---
title: Static sites
description: Declare static sites and SPAs under @statics, deploy immutable releases, and roll back safely.
---

Static apps live under `@statics/<name>/` with an `app.json` manifest. Caddy serves the active
release directly from disk (`/srv/sites/<name>/current[/<root>]`); no container runs for a static
site.

## Manifest

`/opt/host/@statics/site/app.json`:

```json
{
  "schemaVersion": 1,
  "name": "site",
  "type": "static",
  "enabled": true,
  "domains": ["example.com", "www.example.com"],
  "wwwRedirect": "to-apex",
  "root": ".",
  "index": "index.html",
  "spa": false,
  "compression": true,
  "headers": {
    "X-Frame-Options": "SAMEORIGIN",
    "Referrer-Policy": "strict-origin-when-cross-origin"
  },
  "subpaths": []
}
```

| Field | Required | Default | Notes |
| :--- | :---: | :--- | :--- |
| `schemaVersion` | yes | — | Must be `1` |
| `name` | yes | — | Lowercase slug; must match directory name; reserved names rejected |
| `type` | yes | — | Must be `"static"` |
| `enabled` | yes | — | Disabled apps are excluded from routing |
| `domains` | yes | — | One or more hostnames; domains must be unique across enabled workloads |
| `wwwRedirect` | no | `"none"` | `"none"`, `"to-apex"`, or `"to-www"`; only takes effect when both the `www` and apex forms are listed |
| `root` | no | `"."` | Relative directory inside the active release to serve |
| `index` | no | `"index.html"` | Index file name |
| `spa` | no | `false` | Fallback to `index` for unmatched routes |
| `compression` | no | `true` | Enable zstd/gzip encoding in Caddy |
| `headers` | no | `{}` | Header name/value map; newlines, braces, and semicolons rejected; `X-Frame-Options: SAMEORIGIN` is added when absent |
| `subpaths` | no | `[]` | Reverse-proxy specific paths to an enabled web service |

A `subpath` entry has `path` (e.g. `/api/*`), `service`, and optional `stripPrefix` and `websocket`
(both default `false`). Subpaths are emitted longest-prefix first; `stripPrefix: true` uses Caddy
`handle_path`.

## Deploying a release

Build the site in CI (or locally), then deploy a directory or archive:

```sh
# Directory of built files
hostctl apps deploy site --from ./dist

# Archive: .tar.gz, .tgz, .tar, or .zip
hostctl apps deploy site --from site-8f3a1c2.tar.gz --tag 8f3a1c2

# Preview the release without mutating state (validates/extracts into a tempdir)
hostctl apps deploy site --from ./dist --dry-run
```

`--tag` (alias `--release`) sets the suffix of the release id and must include `--from`: deploying
a static app without `--from` fails with a validation error. `--force` is accepted for parity but
has no effect because static deploys have no health gate.

What happens:

1. The static manifest is validated (required fields, slug, name must match directory, and the app
   must be of type `static`).
2. A release id is `<UTC timestamp>-<suffix>`, where the timestamp is `YYYYMMDD-HHMMSS` and the
   suffix is either the sanitized `--tag`/`--release` (alphanumeric plus `-_.`, trimmed of `.`,
   truncated to 64 chars; full hex strings longer than 7 chars are shortened to 7) or 7 random hex
   characters. Collisions get a `-2`, `-3`, ... suffix.
3. Directories are copied or archives extracted into a temporary `releases/.staging-<uuid>`
   directory. Archive entries are checked for Zip/Tar Slip (absolute paths, drive prefixes,
   `..` traversal, escaping symlinks, writes through symlink ancestors) and archives are bounded by
   `maxUploadMb` (default 50 MB).
4. The staging directory is renamed to an immutable release directory
   `@statics/<name>/releases/<release-id>/`.
5. The `current` symlink is atomically swapped to `releases/<release-id>`.
6. Releases beyond `staticRetention` (default 5) are pruned, always keeping the active release.

If promotion fails, the orphaned release directory is removed so it cannot appear as a rollback
target. `--dry-run` performs the manifest and archive/directory validation without mutating state.
After a real deploy the CLI refreshes `@runtime/registry.json`; it does **not** reload Caddy.
Run `hostctl system sync` after the first deploy or after manifest changes to compile and apply
routes.

## Rollback

```sh
hostctl apps rollback site                 # previous release
hostctl apps rollback site --to <release>  # explicit release id
```

Rollback only switches the `current` symlink (and records the active release); it does not rebuild
or re-upload anything and needs no Caddy reload. The previous release is the release immediately
before the current one in the sorted `releases/` listing; an explicit `--to` must name an existing
release directory. `--dry-run` reports the target without switching. The CLI refreshes the registry;
the Web UI triggers a best-effort registry/route staging refresh.

List releases from the app detail page in the Web UI, or inspect `@statics/<name>/releases/`
directly. The CLI has no working `apps status` command in the preview (`Unsupported`).

## Static manifest changes

After editing `app.json` (domain, headers, SPA flag, subpath proxies), reconcile:

```sh
hostctl system sync
```

`system sync` validates all manifests and conflicts, rebuilds the registry, compiles routes into a
staging file, validates them with Caddy, and swaps/reloads. If validation fails, the live
`routes.caddy` is untouched and the staging file is removed. If validation succeeds but `caddy
reload` fails, hostctl restores the previous `routes.caddy` from `routes.caddy.bak` and reloads it.
Both failures return exit code 7 while the registry update from `system sync` remains written.

## Security notes

- hostctl never executes scripts or binaries from `@statics`; files are served as static assets
  only.
- Header values are validated and compiled into a bounded Caddy route; there is no raw Caddy field.
- Upload archives are size-checked and path-traversal checked before extraction.

## Next

- [Web services](/docs/guides/web-services/)
- [Routing and TLS](/docs/guides/routing-and-tls/)
- [CI/CD deploys](/docs/guides/ci-cd/)
