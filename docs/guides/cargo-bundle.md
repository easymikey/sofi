# Bundle used components with Cargo

Sofi generates typed Rust bindings, traces which Web Components your templates use, and bundles their JavaScript into a single tree-shaken module. You can either invoke the installed `sofi` CLI from `build.rs` (`sofi::cli_build`) so Oxc stays out of your application's `Cargo.lock`, or embed the bundler directly (`sofi::build`). Both paths work without Node.js and work offline once packages are cached.

## Recommended: CLI-backed `build.rs` (`sofi::cli_build`)

Install `sofi-cli` matching your `sofi` library version (`cargo binstall sofi-cli` or `cargo install --locked sofi-cli`). Set `SOFI_BIN` if the matching `sofi` binary is not first on `PATH`; when the CLI and library generator versions differ, Cargo prints a warning and rebuilds whenever `SOFI_BIN` changes.

```toml
[dependencies]
sofi = { version = "0.7", features = ["htmx"] }
axum = "0.8"
maud = { version = "0.27", features = ["axum"] }

[build-dependencies]
sofi = { version = "0.7", default-features = false }
```

In `build.rs`, call `sofi::cli_build::sync_out_dir_axum` (equivalent to `sofi build --workspace . --out-dir "$OUT_DIR" --emit-cargo-rerun --axum`), or `sync_out_dir` when not using Axum:

```rust
fn main() -> Result<(), sofi::cli_build::CliBuildError> {
    sofi::cli_build::sync_out_dir_axum(std::path::Path::new("."))
}
```

At the crate root, bind `OUT_DIR/ui.rs` with `sofi::ui!()` (or `sofi::ui!(htmx)` for [strict HTMX checks](backends.md#strict-htmx-attribute-checking), or `sofi::ui!(pub htmx)` in a shared workspace UI crate):

```rust
sofi::ui!(htmx);
use ui::prelude::*;

fn page() -> Markup {
    html! {
        head {
            (ui::bundle_head_markup())
            (ui::scripts_markup())
        }
        body { h1 { "Components" } }
    }
}

fn app() -> axum::Router {
    axum::Router::new()
        .route("/", axum::routing::get(async || page()))
        .merge(ui::assets_router())
}
```

`ui::bundle_head_markup()` emits `<link rel="stylesheet">` tags for configured stylesheets followed by the single `<script type="module">` bundle. `ui::scripts_markup()` emits `<script defer src="...">` tags for standalone scripts such as `htmx.min.js` inferred from `package.json` or listed in `assets`. Include both once in `<head>`; do not add import maps, `script_tags`, or repeat them in htmx fragments.

When multiple CEM libraries are configured in `ui.rs`, select one explicitly inside `mod ui`:

```rust
mod ui {
    sofi::include_ui!(crate::ui::lib_shoelace_style_shoelace, htmx);
}
use ui::prelude::*;
```

Pass a second string argument if `[build].module` is customized: `sofi::include_ui!(crate::ui::lib_shoelace_style_shoelace, "/widgets.rs", htmx);`.

## Embedded `build.rs` (`sofi::build`)

If installing `sofi-cli` in the build environment is inconvenient, enable `features = ["axum", "maud"]` (or `["build", "maud"]` without Axum) on `sofi` in `[build-dependencies]`. When `maud` is enabled, `[build].backend` defaults to `"maud"` automatically:

```rust
fn main() -> Result<(), sofi::build::BuildError> {
    sofi::build::sync_used_bundle_axum()
}
```

For non-Axum apps, call `sofi::build::sync_used_bundle()`. For explicit workspace or output directories, call `sofi::build::emit_axum_bundle(workspace_root)` or `sofi::build::sync_bundle(root, out, OutputMode::Axum, cargo)`. Do not invoke both `cli_build` and `build` against the same `OUT_DIR`.

## How Sofi selects and bundles components

Add a component builder, `Tag` variant, or literal tag anywhere under `src/` (including htmx fragment handlers) or an existing `templates/` directory and run `cargo run`. Sofi traces matching components, manifest dependencies, and ESM imports, prunes unused exports via `package.json` `sideEffects` and `/* @__PURE__ */` annotations so `oxc_minifier` performs cascade dead-code elimination, and minifies Lit ``css`...` `` template literals via `css-tokenize`.

If `templates/` does not exist yet, Cargo watches its parent directory until it is created. If `target/` shares that parent directory, build artifacts can trigger `build.rs` reruns; keep `CARGO_TARGET_DIR` outside the crate or set `scan = ["src"]` under `[package.metadata.sofi.vendor]`.

Dynamically constructed tag strings cannot be detected statically; write literal tags or typed builders. If nothing is selected while actual markup contains unknown custom tags, Cargo warns with the tag names and suggests checking spelling or configured libraries.

## Tokens and CSS themes

Bundled stylesheets also supply names for use in Rust. For example, `--kit__bg-success1: green` generates `ui::tokens::BG_SUCCESS1`, a `&str` containing `"var(--kit__bg-success1)"`, ready for inline `style={ ... }` blocks (see [Styling](styling.md)). Only custom property declarations count; `var(...)` references do not. A namespace ending in `__` is stripped from the Rust constant name, not the CSS value.

For a class selector `.theme-ocean`, use `ui::Theme::Ocean.as_str()` on the theme container. Classes ending in `DayThemeClass` or `NightThemeClass` yield `Day` or `Night`; `Display` returns the class name without a leading dot.

These helpers are omitted when there are no matching names. Repeated declarations share one constant; distinct CSS names normalizing to the same Rust identifier get numbered suffixes in sorted order, independent of stylesheet order. Discovery skips nesting beyond 64 rule blocks or selector functions.

## Configuration, static assets, and budgets

`build.rs` reads `[package.metadata.sofi]` in `Cargo.toml` first, falling back to `sofi.toml` beside it, and loads `[pins]` from `sofi.lock` when present (see the [`Cargo.toml` and `sofi.lock` guide](cargo-toml.md)). Keep only one configuration source when using the CLI, which rejects ambiguous projects. Example standalone `sofi.toml`:

```toml
[build]
module = "ui.rs"   # optional filename in OUT_DIR
backend = "maud"   # default for libraries without output and shared head helper

[vendor]
dir = "static/vendor"  # CLI only; Cargo writes exclusively under OUT_DIR
url-prefix = "/vendor" # asset mount path and URL prefix in head

[dependencies]
"@acme/ui" = { path = "../ui", assets = ["dist/tokens.css"] }
```

- All configured CEM libraries get typed bindings even when unused; only JavaScript bundling is pruned by usage. A single library's builders sit directly in `ui`; multiple libraries sit under `ui::lib_<normalized_name>::*` so independent `Tag` enums never collide.
- Per-library `output` rules (`backend`, `types`, `tokens`, `only`, `except`, `rename`, `strip-prefix`) still apply, though Cargo never writes to `output` or `[vendor].dir`.

### Static asset delivery and `.gz` pre-compression

- Package `assets` preserve their package-relative URLs, including directory contents. List CSS alongside any fonts or images it references. Project `tokens` CSS files are embedded as well.
- Standalone scripts such as `htmx.min.js` are served by `assets_router()` and emitted by `ui::scripts_markup()`.
- Without Axum, `BUNDLE_FILENAME`, `BUNDLE_BYTES`, and `ASSETS` (URL, MIME type, and bytes) expose everything in memory. For disk serving, mount `ServeDir::new(ui::ASSETS_DIR)` at the configured prefix (debug builds point into `OUT_DIR`; release builds use relative `sofi-assets`).
- With `assets_router()`, only the compiled binary is needed. During the build, Sofi pre-compresses compressible assets as `.gz` artifacts alongside the raw bytes and serves `Content-Encoding: gzip` + `Vary: Accept-Encoding` when the client sends `Accept-Encoding: gzip`.
- The hashed JS bundle and `<stem>.<12-hex-sha256>.css` stylesheets use `Cache-Control: public, max-age=31536000, immutable`. Stable URLs (stylesheets, fonts, htmx, other assets) use `no-cache` with a quoted SHA-256 `ETag` computed at build time; matching conditional `GET` and `HEAD` requests return `304 Not Modified` without a body. Source maps use JSON MIME; unknown extensions fall back to `application/octet-stream`.

### Bundle size budgets

Set optional byte limits in `Cargo.toml` (`[package.metadata.sofi.build.budget]`) or `sofi.toml`:

```toml
[build.budget]
js = "150 KB"
css = "32 KiB"
total = 175000
```

Integers specify bytes; `KB` uses 1000 bytes and `KiB` uses 1024 bytes (`B`, `MB`, `GB`, `MiB`, `GiB` are supported case-insensitively). Equality is allowed, and omitted limits are unchecked.

Both `sofi::build` and `sofi build` measure the uncompressed JS bundle and the deduplicated sum of included CSS stylesheets, excluding standalone scripts, fonts, and other assets. Exceeding a budget fails the build with actual vs. limit sizes before overwriting outputs. On cache hits, budgets are checked against existing output files without re-running Oxc.

`minify_css = true` applies only to `sofi sync --bundle` and `sofi vendor --bundle` (calling `lightningcss --minify`). Cargo builds embed CSS verbatim and warn if `minify_css = true` is set; pre-minify CSS if you need smaller `OUT_DIR` stylesheets.

### Rebuilds and offline builds

- Each text input (manifests, `package.json`, `.d.ts`, JS, JSON, CSS, and [scanned sources](../reference/sofi-toml.md#vendor-keys)) is capped at 64 MiB. Copied binary assets are not subject to this text limit.
- Warm builds rescan sources and check inputs. The SHA-256 fingerprint (accelerated on Unix via device/inode/size/timestamp metadata index under `OUT_DIR`) skips codegen and Oxc when inputs and outputs are unchanged. Put local packages outside `OUT_DIR`; symlinks inside input trees are rejected. If you delete files manually from `OUT_DIR`, run `cargo clean -p <app>` before rebuilding.
- During online `cargo build`, `cargo run`, or `cargo run --locked`, if pinned tarballs from `sofi.lock` or `[pins]` are missing from the local cache (`$XDG_CACHE_HOME/sofi` or `~/.cache/sofi`), `build.rs` and `sofi build` invoke `sofi fetch` automatically when `sofi-cli` is installed.
- Setting `CARGO_NET_OFFLINE=true` (including `cargo build --offline`) or `SOFI_OFFLINE=1` disables all network access and returns `BuildError::MissingPackage` ([`SOFI0109`](../diagnostics/SOFI0109.md)) if a pin is missing. Pre-seed Cargo and Sofi caches with `sofi fetch` before offline CI builds.

## Browser reload during development

With the `axum` feature (`sync_used_bundle_axum` or `sofi build --axum`), debug builds add a small inline `EventSource` listener to `bundle_head_markup()` and a `/__sofi_reload` SSE route to `assets_router()`. Restart the server manually or with `cargo watch -x run` / `bacon run`. The browser reloads when the server process restarts, not on initial connect or reconnect to the same process. No Node.js or file polling is used. Reserve `/__sofi_reload` and allow the inline script in your development CSP. When `debug_assertions` are disabled (release builds), neither the route nor the listener is compiled in.
