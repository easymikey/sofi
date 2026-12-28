# Configuring projects in `Cargo.toml` and `sofi.lock`

Sofi stores npm dependencies, build options, and registry routes under `[package.metadata.sofi]` in `Cargo.toml`, while keeping exact transitive versions and `sha512` checksums in an adjacent `sofi.lock` file. This avoids a separate `sofi.toml` and keeps transitive npm pins out of `Cargo.toml`.

## How `Cargo.toml` + `sofi.lock` work together

`[package.metadata.sofi]` replaces `sofi.toml`. CLI commands select `Cargo.toml` when that section is present and reject projects that define both `[package.metadata.sofi]` and `sofi.toml`. When both files exist, `build.rs` gives priority to `Cargo.toml`.

`sofi.lock` holds a single `[pins]` table with exact `version` and `integrity = "sha512-..."` (`sha256-` and `sha384-` are also supported) for every direct and transitive package:

```toml
[pins]
"@shoelace-style/shoelace" = { version = "2.20.1", integrity = "sha512-..." }
"htmx.org" = { version = "2.0.11", integrity = "sha512-..." }
```

Sofi interacts with `sofi.lock` in two places:

- When `Cargo.toml` contains `[package.metadata.sofi]` without an inline `[package.metadata.sofi.pins]` table, `sofi add`, `sofi update`, `sofi remove`, `sofi prune`, and `sofi fetch` read and update `sofi.lock` next to `Cargo.toml`.
- During `build.rs` (via `sofi::build` or `sofi build`), when `sofi.lock` sits beside the configuration, Sofi loads `[pins]` from it. Having pin entries in both `sofi.lock` and `[pins]` in configuration is a build error.

`build.rs` emits `cargo:rerun-if-changed` directives for `Cargo.toml` and `sofi.lock`, and hashes `sofi.lock` into the `OUT_DIR` SHA-256 fingerprint. Any version update in `sofi.lock` invalidates the build cache and regenerates bindings and bundles. Single-file configuration with inline `[package.metadata.sofi.pins]` inside `Cargo.toml` remains supported when no `sofi.lock` is present.

If pinned packages from `sofi.lock` or `[pins]` are not yet in the local cache when running `cargo run`, `cargo build`, or `cargo run --locked`, `sofi::build` and `sofi build` fetch them automatically via `sofi fetch`. Setting `CARGO_NET_OFFLINE=true` (including `cargo build --offline`) or `SOFI_OFFLINE=1` disables all network calls and returns `BuildError::MissingPackage` (`SOFI0109`). Pre-populate the cache with `sofi fetch` before offline or CI builds.

## All `Cargo.toml` sections and keys

Full configuration example in `Cargo.toml`:

```toml
[package.metadata.sofi]
registry = "https://registry.npmjs.org/"

[package.metadata.sofi.registries.internal]
url = "https://npm.example.com/repository/npm-private/"
scopes = ["@internal"]
strict-ssl = true

[package.metadata.sofi.build]
module = "ui.rs"
backend = "maud"
budget = { js = "75 KB", css = "55 KB", total = "120 KB" }
data-attributes = ["data-id", "data-confirm"]

[package.metadata.sofi.vendor]
url-prefix = "/vendor"
scan = ["src", "crates/*/src"]

[package.metadata.sofi.dependencies]
"@shoelace-style/shoelace" = "2.20.1"
"htmx.org" = "2.0.11"
```

### `[package.metadata.sofi]`

Top-level `registry` sets the default npm registry URL for packages without a scope route.

### `[package.metadata.sofi.registries.<name>]`

A named registry routes one or more npm scopes and defines their TLS policy:

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `url` | String | Required | npm registry API base URL |
| `scopes` | List of strings | `[]` | `@scope` prefixes routed to this URL |
| `strict-ssl` | Boolean | `true` | Verify TLS certificates for requests to this URL |

### `[package.metadata.sofi.build]`

Controls generated module output, bundle budgets, and template validation:

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `backend` | String | `"maud"` when `maud` feature is enabled in `build.rs`, else `"html"` | Binding and head-helper backend (`"maud"`, `"html"`, `"leptos"`, or `"dioxus"`). Defaults to `"maud"` automatically in `build.rs` when `sofi` enables `maud`. |
| `budget` | Table | Unset | `js`, `css`, and `total` byte limits (integer bytes or `"75 KB"` / `"32 KiB"` / `"1 MB"`). Checks the uncompressed JS bundle and summed CSS stylesheets, excluding standalone copied scripts such as `htmx.min.js`. |
| `module` | String | `"ui.rs"` | Generated Rust filename inside `OUT_DIR` |
| `data-attributes` | List of strings | Unset | Exact `data-*` allowlist checked in `htmx` mode. `[]` rejects all `data-*` attributes; omitting the key permits any name. |
| `minify_css` | Boolean | `false` | Runs `lightningcss --minify` during `sofi sync --bundle` and `sofi vendor --bundle`. Cargo `build.rs` embeds CSS without external minification. |

### `[package.metadata.sofi.dependencies]`

Most libraries and plain browser packages need only a version string or semver range:

```toml
[package.metadata.sofi.dependencies]
"@shoelace-style/shoelace" = "2.20.1"
"htmx.org" = "2.0.11"
```

For packages without `customElements` and without explicit `assets`, `bundle`, or codegen keys, Sofi automatically inspects `package.json`: it picks CSS from `style`, `exports["."]` (`style` or a `.css` `default`), or a `.css` `main`, and picks minified browser files (`.min.js` or `.css`) from `unpkg` and `jsdelivr`.

Replace the version string with a table when a library needs tag filtering, a local path, or explicit assets:

| Key | Type | Description |
| --- | --- | --- |
| `path` | String | Local package directory relative to `Cargo.toml` (exclusive with `version`) |
| `version` | String | npm semver range (exclusive with `path`) |
| `registry` | String | npm registry URL for a scoped package (requires `version`) |
| `only` | List of strings | Tag globs (`*`, `?`) to keep |
| `except` | List of strings | Tag globs (`*`, `?`) to exclude |
| `rename` | List of strings | `"FROM=TO"` rename rules (first match wins) |
| `strip-prefix` | String | Tag prefix stripped from generated Rust type names (e.g. `"sl-"`) |
| `assets` | List of strings | Extra package files or directories (CSS, fonts, scripts, source maps) |
| `tokens` | List of strings | CSS files relative to `Cargo.toml` whose `--*` variables populate `pub mod tokens` |
| `types` | String | Directory containing `.d.ts` / `.d.mts` / `.d.cts` files when different from `package.json` `types` |
| `meta` | Boolean | Emit reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`, `STATES`, `CSS_PROPERTIES`) |
| `serde` | Boolean | Emit `serde::Serialize` and `serde::Deserialize` on string-literal union enums |
| `backend` | String | Override the backend for this library (`"maud"`, `"html"`, `"leptos"`, `"dioxus"`) |

See the [`sofi.toml` reference](../reference/sofi-toml.md) for all keys including `output`, `layout`, `loader`, `bundle`, `used`, and `import-base`.

### `[package.metadata.sofi.vendor]`

Controls asset URL prefixes and used-component source scanning:

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `url-prefix` | String | `"/vendor"` | URL prefix used by `ui::assets_router()` and head helpers |
| `scan` | List of strings | `[]` (`src/` and `templates/`) | Relative directories, files, or globs (`*`, `**`, `?`) scanned for used components, e.g. `["src", "crates/*/src"]` |
| `dir` | String | Required for CLI | Output directory for `sofi vendor` and `sofi sync`; `build.rs` writes only under `OUT_DIR` |
| `used` | Boolean | `false` | Restrict CLI Rust bindings and copied JS to components found in sources (`build.rs` always bundles only used JS) |
| `bundle` | Boolean | `false` | Bundle and minify reachable ESM modules (CLI; `build.rs` always bundles) |

## Registry auth without `.npmrc`

Private npm registries do not require an `.npmrc` file; pass credentials through environment variables:

- For the default `registry`, set `SOFI_REGISTRY_TOKEN` (sends `Authorization: Bearer <token>`) or `SOFI_REGISTRY_AUTH` (sends `Authorization: Basic ...`; accepts either `user:password` or pre-encoded Base64).
- For a named `[package.metadata.sofi.registries.<name>]`, set `SOFI_REGISTRIES_<NAME>_TOKEN` or `SOFI_REGISTRIES_<NAME>_AUTH`. `<NAME>` uppercases ASCII letters and replaces any non-alphanumeric characters (such as `-`) with `_` (for example, `acme-npm` becomes `SOFI_REGISTRIES_ACME_NPM_TOKEN`).

Sofi binds each credential strictly to the target registry's host, port, and path prefix and never forwards `Authorization` headers to third-party hosts or across redirects. Existing `.npmrc` files remain supported as a fallback (`:_authToken`, `:_auth`, `:username` + `:_password`, with `${VAR}` expansion).

## Axum integration and multi-crate workspaces

In the crate containing `[package.metadata.sofi]`, add `build.rs`:

```rust
fn main() -> Result<(), sofi::build::BuildError> {
    sofi::build::sync_used_bundle_axum()
}
```

At the crate root, add `sofi::ui!(htmx);` (or `sofi::ui!();` without strict `hx-*` checks). The generated `ui` module provides three helpers for Axum and Maud:

- `ui::bundle_head_markup()` returns `maud::Markup` with `<link rel="stylesheet">` tags for configured stylesheets (including tokens) and a `<script type="module">` for the tree-shaken JS bundle (plus the dev live-reload script in debug builds).
- `ui::scripts_markup()` returns `maud::Markup` with `<script defer src="...">` tags for plain browser scripts such as `htmx.min.js` inferred from `package.json` or listed in `assets`.
- `ui::assets_router()` returns an `axum::Router` serving the JS bundle, stylesheets, and assets from process memory under `url-prefix` with build-time `.gz` compression, `ETag`/`304`, and immutable cache headers.

Local Rust components work alongside Web Components in the same `html!` macro across three tag families: `kit-*` (module `kit`), `*-kit-*` (`<prefix>_kit`), and `*-ui-*` (`<prefix>_ui`) in caller scope. For example, with `mod acme_kit;` in scope, `acme-kit-document-table` constructs `acme_kit::DocumentTable::new()`.

To share one design system across a Cargo workspace (for example in `acme_ui`), call `sofi::ui!(pub htmx);` at the `acme_ui` crate root instead of `sofi::ui!(htmx);`. `build.rs` and `sofi.lock` stay in `acme_ui`, while downstream crates such as `acme_app` depend on `acme_ui` as a normal Rust crate:

```rust
use acme_ui::ui::prelude::*;

async fn page() -> Markup {
    html! {
        head {
            (acme_ui::ui::bundle_head_markup())
            (acme_ui::ui::scripts_markup())
        }
        body {
            sl-button { "Save" }
        }
    }
}
```

When templates live in sibling workspace crates, list them in `scan` under `[package.metadata.sofi.vendor]` in `acme_ui` (for example `scan = ["src", "../acme_app/src"]`) so `build.rs` includes every component they use in the JS bundle.
