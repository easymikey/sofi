# `sofi.toml` configuration

```toml
[dependencies]
"@shoelace-style/shoelace" = { version = "^2", backend = "maud", output = "src/shoelace.rs", strip-prefix = "sl-", assets = ["dist/assets"] }
"@acme/ui" = { path = "../ui-kit", output = "src/ui.rs", only = ["acme-*"], rename = ["acme-*=ui-*"] }
"htmx.org" = "^2.0.0"

[pins]
"@shoelace-style/shoelace" = { version = "2.20.1", integrity = "sha512-..." }
```

## Default registry

Set `registry = "https://npm.example.com/"` at the top level, or under `[package.metadata.sofi]` in `Cargo.toml`. Sofi uses that URL for packages without a scope route.

`sofi registry default <URL>` writes this field while preserving existing scope routes and pins. See [registry configuration](../guides/packages.md#configure-npm-registries) for route priority and environment auth (`SOFI_REGISTRY_TOKEN`, `SOFI_REGISTRY_AUTH`, `SOFI_REGISTRIES_<NAME>_*`).

## `[registries.<name>]` keys

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `url` | string | Required | npm registry URL |
| `scopes` | list of strings | `[]` | npm scopes to route to this URL, including the leading `@` |
| `strict-ssl` | boolean | `true` | Verify certificates for HTTPS requests within this registry URL |

Scopes apply to direct and transitive packages. Each scope must have one URL across named registries and dependency entries. Named registries with the same URL must agree on `strict-ssl`.

Use `sofi registry set @scope URL` to add or move one scope. The command keeps pinned versions and the TLS settings of existing endpoints.

An entry with no scopes can set the TLS policy for the default registry when their URLs match. For Cargo metadata, use `[package.metadata.sofi.registries.<name>]`.

## `[dependencies.<name>]` keys

Every entry needs either `path` or `version` (bare version strings such as `"htmx.org" = "^2.0.0"` are shorthand for `{ version = "^2.0.0" }`). Paths resolve relative to the config file.

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `path` | string | — | Local package directory (exclusive with `version`) |
| `version` | string | — | npm semver range satisfied by `[pins]` (exclusive with `path`) |
| `registry` | string | — | npm registry URL for the package's scope. Requires a scoped npm package and `version`. |
| `output` | string | — | Target `.rs` file, or directory for `modules`/`features` layouts |
| `backend` | string | `"html"` | `"html"`, `"maud"`, `"leptos"`, or `"dioxus"` |
| `layout` | string | `"file"` | `"file"`, `"modules"` (`mod.rs` + per-tag files), or `"features"` (gated by tag feature) |
| `loader` | string | `"import-map"` | `"import-map"` generates import map/script helpers; `"bundle"` omits them |
| `bundle` | string | — | Single `.min.js` path in the package to vendor (requires `loader = "bundle"`) |
| `assets` | list | `[]` | Extra package files or directories for `sofi vendor` (only `.map` when `bundle` is set) |
| `types` | string | `package.json` `types` or manifest dir | Directory of `.d.ts` / `.d.mts` / `.d.cts` files |
| `only` | list | `[]` (all) | Tag globs (`*`, `?`) to keep |
| `except` | list | `[]` | Tag globs (`*`, `?`) to skip |
| `rename` | list | `[]` | `"FROM=TO"` tag rewrite rules; first match wins, Rust names keep original tag |
| `strip-prefix` | string | — | Literal tag prefix omitted from generated Rust names (e.g. `"sl-"`) |
| `meta` | boolean | `false` | Emit reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`, `STATES`, `CSS_PROPERTIES`) on server backends |
| `serde` | boolean | `false` | Emit manual `serde::Serialize` and `serde::Deserialize` impls on literal-union attribute enums |
| `tokens` | list | `[]` | CSS files (relative to config) whose `--*` custom properties become `pub mod tokens` constants |
| `used` | boolean | `false` | Tree-shake generated bindings for this entry to components used in project sources (requires `output`) |
| `import-base` | string | `[vendor].url-prefix` or `"/vendor"` | Base URL path for `IMPORT_MAP` and module script helpers (requires `output`) |

<a id="vendor-keys"></a>

## `[vendor]` keys

Configure default vendoring, `--used` source scanning, and ESM bundling for `sofi vendor`, `sofi gen`, `sofi sync`, and `sofi::build`. For Cargo metadata, use `[package.metadata.sofi.vendor]`.

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `dir` | string | Required | Directory where vendored files and bundles are written |
| `url-prefix` | string | `"/vendor"` | URL prefix for serving vendored files and bundles |
| `used` | boolean | `false` | Tree-shake generated Rust bindings and vendored JS to components used in project sources |
| `bundle` | boolean | `false` | Bundle and minify reachable ESM modules into `<dir>/bundle.<hash>.js` |
| `scan` | list of strings | `[]` (default layout) | Relative directories, files, or glob patterns (`*`, `**`, `?`) scanned for `--used` components (e.g. `["src", "crates/*/src", "templates"]`); when empty, scans Rust under `src/` and templates under `templates/`. The CLI also scans `**/*.html` |

Sofi recognizes `.rs` as Rust and `.html`, `.htm`, `.jinja`, `.jinja2`, `.j2`, and `.tera` as markup in scan paths. Under `templates/` it also scans `.txt`, `.md`, `.xml`, `.tmpl`, `.tpl`, `.hbs`, `.handlebars`, `.mustache`, `.liquid`, and `.twig` as markup. Other extensions and extensionless files are skipped, even when matched by a glob.

Each scanned source must be UTF-8 and at most 64 MiB. If Sofi cannot traverse a directory or read a selected source, CLI `--used` keeps all otherwise selected components. Cargo builds instead report an error naming the affected path.

Missing scan targets and globs with no matches contribute no sources. Cargo watches missing targets and the directory before the first wildcard so that creating them triggers a rescan. Cargo reruns the build script while a watched path is missing.

### Cleanup and vendor ownership

Point `dir` at an ordinary directory or a path that does not exist yet; `sofi vendor` and `sofi sync` refuse symlinks at the output root. Stale modules and previous JS/CSS bundles are pruned only when Sofi can verify ownership of the previously published files against user state in `$XDG_STATE_HOME/sofi/vendor-v1` (defaulting to `~/.local/state/sofi/vendor-v1`). On mismatch, `sofi sync --check` exits `1` (drift) without writing, and attempting to delete a modified or foreign file aborts before publishing ([`SOFI0805`](../diagnostics/SOFI0805.md), exit `2`).

### CSS minification and bundle size budgets

Enable bundling in `sofi sync` and `sofi vendor` with `--bundle` or `bundle = true` in `[vendor]` (for Cargo metadata, prefix tables with `package.metadata.sofi.`, e.g. `[package.metadata.sofi.build.budget]`):

```toml
[vendor]
dir = "static/vendor"
bundle = true

[build]
minify_css = true

[build.budget]
js = "150 KB"
css = 32768
total = "170 KiB"
```

Sofi minifies JS with Oxc (including `@__PURE__` DCE and Lit ``css`...` `` minification). Under `sofi sync --bundle` and `sofi vendor --bundle`, `minify_css = true` pipes concatenated CSS through `lightningcss --minify` on `PATH` and computes `bundle.<hash>.css` from the final bytes. During [Cargo builds](../guides/cargo-bundle.md), CSS is embedded verbatim without running `lightningcss`.

`js`, `css`, and `total` accept nonnegative byte integers or size strings (`B`, `KB`, `MB`, `GB`, `KiB`, `MiB`, `GiB`). Exceeding a limit fails with exit code `2` before writing or removing outputs.

## Notes

- **`Cargo.toml` metadata and `sofi.lock`**: Place configuration under `[package.metadata.sofi]` in `Cargo.toml` instead of `sofi.toml`. When inline `[package.metadata.sofi.pins]` is absent, CLI commands read and update `[pins]` in adjacent `sofi.lock`, and `build.rs` loads `sofi.lock` automatically. Inline `[package.metadata.sofi.pins]` remains supported for single-file configs, but defining pins in both `Cargo.toml` and `sofi.lock` is an error. The CLI rejects projects with both `sofi.toml` and `[package.metadata.sofi]`; `build.rs` prefers `Cargo.toml`. See [Configuring `Cargo.toml` and `sofi.lock`](../guides/cargo-toml.md).
- **`package.json` auto-inference**: For packages without `customElements` and without explicit `assets`, `bundle`, or codegen keys, `build.rs` automatically includes CSS from `style`, `exports["."]` (`style` or `.css` `default`), or a `.css` `main`, plus minified browser files from `unpkg` and `jsdelivr`.
- **Entries without `output`**: Table entries without `output` (such as `sofi init --build-rs` libraries) and bare-range script packages (`"htmx.org" = "^2.0.0"`) are pinned and vendored, and skipped by `sofi gen`. Setting `layout`, `loader` (without `bundle`), `used`, or `import-base` without `output` is an error; `backend`, `types`, `only`, `except`, `rename`, `strip-prefix`, `meta`, `serde`, and `tokens` are allowed without `output` for `sofi::build` (`build.rs`) and `sofi lint`.
- **`[pins]`**: Managed by `sofi add`, `sofi update`, `sofi remove`, and `sofi prune` (in `sofi.lock`, `sofi.toml`, or `[package.metadata.sofi.pins]`). Stores exact `version` and `integrity` (`sha256-`, `sha384-`, or `sha512-`) for every resolved package.

## Build script

`[build] module` names the generated Rust file (default `ui.rs`); `[build] backend` selects the shared head helper and defaults to `"maud"` in `build.rs` when `maud` is enabled on `sofi`, or `"html"` otherwise. These settings also work under `[package.metadata.sofi.build]`. See [Cargo bundling](../guides/cargo-bundle.md) for asset paths, configuration, and deployment.

`[build] data-attributes` is an optional array of exact `data-*` names, for example `data-attributes = ["data-confirm", "data-id"]`. Use the `data-` prefix followed by one or more lowercase ASCII letters, digits, hyphens, underscores, periods, or colons. Wildcards are not supported.

`sofi::build::sync_used_bundle` embeds the list in every generated typed Maud kit. In [strict `htmx` mode](../guides/backends.md#strict-htmx-attribute-checking), [typed templates](../guides/backends.md#typed-maud-templates) reject unlisted names. An empty array rejects all `data-*` names. Omit the key to keep unrestricted pass-through. Standalone manifest generation does not read this setting.
