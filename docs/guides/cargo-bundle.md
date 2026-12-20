# Bundle used components with Cargo

`sofi init --build-rs` is a one-time project setup. `sofi add` / `update` select packages; `sofi fetch` populates a new machine's integrity-addressed cache. None of those commands run inside a Cargo build. Commit the Sofi configuration (including `[pins]`) and `Cargo.lock`.

```sh
sofi init @acme/ui --backend maud --build-rs
```

This adds `build` and the selected `maud` backend to the app's Sofi build dependency. HTML needs only `build`. For multiple backends, enable each one used by the configured libraries.

Both `sofi new` and `sofi init --build-rs` use the library version linked into the CLI for new Sofi dependencies. It can differ from the CLI version. If you already have a Sofi build dependency, `init` keeps its source and version.

For the embedded router below, use `axum` (which includes `build`) and keep `maud`. Disabling default features avoids compiling the optional Rust pretty-printer. The generated router uses the application's own Axum 0.8 dependency. The build script does not link a web framework or HTTP client.

```toml
[dependencies]
axum = "0.8"
maud = { version = "0.27", features = ["axum"] }

[build-dependencies]
sofi = { version = "0.5", default-features = false, features = ["axum", "maud"] }
```

For [typed Maud templates](backends.md#typed-maud-templates), also add Sofi with only `maud-macro` to `[dependencies]`.

```rust
// build.rs (if it already exists, merge the call rather than replacing it)
fn main() -> Result<(), sofi::build::BuildError> {
    sofi::build::sync_used_bundle()
}
```

```rust
mod ui {
    include!(concat!(env!("OUT_DIR"), "/ui.rs"));
}

fn page() -> maud::Markup {
    maud::html! { head { (ui::bundle_head_markup()) } body { /* your page */ } }
}

fn app() -> axum::Router {
    axum::Router::new()
        .route("/", axum::routing::get(async || page()))
        .merge(ui::assets_router())
}
```

Now add a builder to any `.rs` file under `src/`, including handlers returning only an htmx fragment. Run `cargo run`: Sofi selects matching builders, `Tag` variants and literal tags, including manifest dependencies, and links their browser modules. Templates in an existing `templates/` directory are scanned too. Dynamically assembled tag or Rust names are not static mentions: use a literal or a typed builder. When nothing is selected but actual markup contains unknown custom tags, Cargo warns with the tag names and suggests checking the spelling or configured libraries. Empty pages and ordinary hyphenated Rust strings do not trigger this warning. The CLI and Node are not required on `PATH`.

## Using tokens and themes

Bundled stylesheets also supply names for use in Rust. For example,
`--kit__bg-success1: green` generates `ui::tokens::BG_SUCCESS1`, a `&str`
containing `var(--kit__bg-success1)`, ready for a CSS property value. Only
custom property declarations count; references in `var(...)` do not. The
bundle drops a namespace ending in `__` from the Rust name, not the CSS value.

For a class selector `.theme-ocean`, use `ui::Theme::Ocean.as_str()` as the
class on the theme container. Classes ending in `DayThemeClass` or
`NightThemeClass` yield `Day` or `Night`; `Display` returns the same class
name without a leading dot. These helpers are omitted when there are no
matching names. Repeated declarations share a constant; distinct CSS names
that normalize to the same Rust identifier get numbered suffixes in sorted
order, independent of stylesheet order. Discovery skips nesting beyond 64
rule blocks or selector functions.

## Configuration and outputs

The build script reads `[package.metadata.sofi]` in Cargo.toml first, falling back to `sofi.toml` beside it. Keep only one configuration when using the CLI, which rejects ambiguous projects. Example standalone config for a local library:

```toml
[build]
module = "ui.rs"   # optional filename in OUT_DIR
backend = "maud"   # default for libraries without an output; also selects the shared head helper

[vendor]
dir = "static/vendor"  # for the CLI only; Cargo never writes here
url-prefix = "/vendor" # default mount path, also used in head URLs

[dependencies]
"@acme/ui" = { path = "../ui", assets = ["dist/tokens.css"] }
```

- All configured CEM libraries get their typed bindings, even those not used yet. One library's builders are available directly in `ui`; for multiple libraries use `ui::lib_acme_ui::Button` etc. (scope and name lowercased, punctuation replaced by underscores). This avoids collisions between independently generated `Tag` enums. If libraries specify different backends, choose `[build].backend` explicitly for the shared helper.
- Existing per-library `output` entries still configure backend, `types`, `tokens`, `only`, `except`, rename and prefix rules. The committed output path and `[vendor].dir` are **not** Cargo destinations. Use the `file` layout for the include module. The JS selection, not Rust codegen, is pruned. Existing `sofi sync` and direct manifest generation still work.
- The head contains configured CSS links followed by one module script. Maud gets `Markup`, Askama gets a safe display value, and plain HTML (the `ElementBuf` backend) gets ready-to-insert HTML text. Put it in the document once; don't add import maps, `script_tags` or a second load in fragments.
- Package `assets` are copied under their package-relative URLs, including directory contents. List CSS and its relative resources together. Project `tokens` CSS is embedded too. Explicit extra JS assets such as htmx are served but not automatically executed: include your htmx script as usual. Use static URL-safe filenames and a site-relative mount path.
- `BUNDLE_FILENAME`, `BUNDLE_BYTES`, and `ASSETS` (URL, MIME type and bytes) work without Axum. For disk serving, mount `ServeDir::new(ui::ASSETS_DIR)` at the configured prefix: debug builds use the build output; release builds use the relative directory `sofi-assets`, **not** a build-machine path. Copy the generated directory into your working directory or explicitly pass a deployment-specific path to `ServeDir`. `assets_router()` needs only the binary: it marks the content-hashed JS immutable. Stable URLs (stylesheets, fonts, htmx, and other assets) use `no-cache` with a quoted SHA-256 ETag generated from the bytes at build time. GET and HEAD revalidation return 304 without a body on a match. Source maps use JSON MIME; unknown extensions fall back to `application/octet-stream`.
- Each text input (including manifests, `package.json`, declarations, JavaScript, JSON, CSS and [scanned sources](../reference/sofi-toml.md#vendor-keys)) is limited to 64 MiB. Binary assets copied to the output are not subject to this text limit. This is not a total memory limit.
- A warm build still scans sources and checks inputs. The fingerprint skips code generation and Oxc when selection, configuration, local package contents and assets are unchanged and the expected files exist. A changed input rebundles to `OUT_DIR/sofi-assets`. A missing output is regenerated on the next build-script run. If you manually delete files from `OUT_DIR`, use `cargo clean -p <app>` before rebuilding; generated files are deliberately not Cargo watches. Put local library inputs outside the output tree; symlinks inside input trees are rejected.

Local input paths are deduplicated and the fingerprint uses SHA-256 of their contents. An optional index under `OUT_DIR` reuses digests on Unix when device, inode, size, high-resolution modification and change times all agree. Ambiguous timestamps, unsupported platforms, and missing or unreadable indexes fall back to reading the files. New and removed files still change the path set. This index is disposable; it is not part of the deployed bundle.

- `cargo build --offline --locked` uses only cached crates and Sofi's local package cache. Seed both beforehand (the Sofi cache defaults to `$XDG_CACHE_HOME/sofi` or `~/.cache/sofi`). Pins name immutable fetched tarballs; use a path dependency for a library you edit. A missing pinned package is `BuildError::MissingPackage`, never a build-time download. Library callers can match config, codegen, bundling and I/O variants without parsing messages; build scripts report the actionable diagnostic directly.

## Browser reload during development

With the `axum` build feature, a debug build adds a small inline `EventSource` listener to the head and a root route at `/__sofi_reload`. Restart the server yourself or with `cargo watch -x run` or `bacon run`. The browser reloads when the server process changes, not on the initial connection or when reconnecting to the same process. No Node process or polling of source files is involved. The endpoint sends a short, uncached SSE response with a one-second retry, so no additional stream library is required. Serve a single development process on this origin, allow the inline script in your development CSP, and reserve the reload route. In release builds (debug assertions off), neither the route nor the listener is compiled into the application.
