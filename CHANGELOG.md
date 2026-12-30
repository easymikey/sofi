# Changelog

## [Unreleased]

## [0.8.1] - 2026-12-30

### Features

- **maud:** Support `#[component]` grouped props by shared reference (`props: &ButtonProps<'_>`, including lazy `impl ToHtml` renderers), while preserving by-value, destructured, and single positional reference (`item: &ButtonProps<'_>`) forms.
- **maud:** Support positional `attrs: &Attrs` forwarding (`attrs=(attrs)`) on `#[component]` functions without cloning the attribute collection.

### Fixes

- **maud:** Keep hygienic `children` setter dispatch closures compliant with strict Clippy lints, add diagnostic hints for empty boolean and value component attributes (`prop[]`, `prop?[]`, `prop=()`, `prop=[]`), and verify repeatable `impl ToHtml` / `html_lazy!` rendering on Maud 0.28.

## [0.8.0] - 2026-12-29

### Breaking

- **maud:** Replace `sofi::ui!(...)` with `sofi::slay!()` / `sofi::slay!(pub)` (`slay::head()`, `slay::styles()`, `slay::scripts()`, `slay::router()`, `use slay::*;`) and resolve hyphenated local component tags 1-to-1 (`page-shell` -> `page_shell`).
- **maud:** Replace `SlotText` with `Slot`, remove runtime `Attrs::apply` in favor of compile-time `attrs=(attrs)` on native and generated custom elements, and drop the `askama` backend.
- **config & cli:** Use `sofi.toml` (`[build]` + flat `[dependencies]`) with a versioned sibling `sofi.lock`, drop `.npmrc` and `toml_edit`, and replace nested CLI commands with `init`, `add`, `remove`, `update`, `fetch`, `build`, and `why`.
- **build & codegen:** Fold `sofi-fs` into `sofi`, use `sofi::build::{sync, sync_axum, sync_bundle}` and `Elements::new` / `Codegen::{run, output}`, and remove `sofi::assets`.

### Features

- **maud:** Support Maud 0.27 and 0.28 (`maud-0-28`) with unified `Html`, `ToHtml`, `html_lazy!`, `display`, `render_fn`, `json_script`, and `sse::event`.
- **maud:** Infer `#[derive(Props)]` on `*Props` and destructured struct patterns, auto-convert `String` / `Cow<'_, str>` / `Slot<'_>`, pass `prop={ ... }` markup blocks, lower string literals on generated union attributes (`variant="danger"`), and emit `rust-analyzer` completion hints.
- **bundle & cli:** Bundle ESM and optional Lightning CSS (`minify-css`) in Rust with pre-compressed `.gz` assets, `Secret<T>` credentials, and Graviola + OS trust roots.

### Performance & Fixes

- Trim build dependencies (`miniz_oxide`, no `proc-macro-crate` / `thiserror` / `strsim` / `wildmatch` on default path), prune unused ESM exports, minify Lit `css` templates, keep `sse-swap` independent from `hx-trigger`, skip disabled custom controls in HTMX, and silence unused-helper warnings under `#![deny(unused_imports)]`.

## [0.7.0] - 2026-12-22

### Features

- **cli:** Publish prebuilt release archives (`tar.gz` / `zip`) with `SHA256SUMS` and `[package.metadata.binstall]` for sub-second `cargo binstall sofi-cli` installation
- **cli,build:** Add `sofi build --workspace <DIR> --out-dir <DIR> [--emit-cargo-rerun]` and zero-dependency `sofi::cli_build::sync_out_dir()` shim so downstream `build.rs` scripts can delegate bundling to `sofi-cli` without pulling `oxc_*` into their `Cargo.lock`
- **browser:** Emit version-safe `STYLESHEET_URLS` / `STYLESHEET_TAGS`, include configured `.css` assets automatically in `head_tags` / `head_markup` / `render_page` / `bundle_head_markup`, and emit content-hashed `bundle.<hash>.css` under `--bundle` with stale pruning and `--check` drift detection
- **assets:** Add zero-dependency `sofi::assets` (`AssetTable`, `AssetResponse`, `IMMUTABLE_CACHE_CONTROL`, RFC 9110 `matches_if_none_match`, `weak_etag`, `content_type_for_path`) for serving embedded static files
- **maud:** Add declarative `sofi::include_ui!()` macro, validate static `slot="..."` literals against parent CEM named slots at compile time (with `did you mean` hints), and relax the `maud` dependency pin from `=0.27.0` to `0.27`
- **diagnostics:** Emit `SOFI0622` advisory for unused `[build].data-attributes` entries during `sync_project`, `sofi sync --check`, and `sofi gen`

### Fixes

- **codegen:** Avoid consecutive `} if ` tokens in unformatted (`!pretty`) generated output so `include!(.../ui.rs)` passes `clippy::possible_missing_else` under `-D warnings` without `#[allow]` or `#[expect]`

## [0.6.1] - 2026-12-21

### Features

- **maud:** Add `#[derive(Props)]` and `#[component(props)]` (or a `#[props]` parameter) for components that take one props struct instead of many positional arguments
- **maud:** Add `prop?[cond]` and `prop[cond]` for runtime `bool` props, `prop=[opt]` for `Option` props, and `Option<String>` for `class`

### Fixes

- **maud:** Allow the generated render function of a `#[component]` to take more than seven arguments without a Clippy `too_many_arguments` error

## [0.6.0] - 2026-12-21

### Breaking

- **build:** Enable non-HTML backends alongside `build` or `axum` (`maud` in `[build-dependencies]` and `maud-macro` in `[dependencies]`), and `codegen` or `pretty` when `default-features = false`
- **build:** Return `BundleError` from bundle and registry helpers, and use `codegen.reconcile(&disk)` to preview stale module cleanup
- **sofi-core:** Group `Generate.bindings`, `Sync.assets` and `Report.changes`, use `Arc<Release>` with `PackumentResponse`, and set `Responses::sofi_version` for `init --build-rs`

### Features

- **codegen:** Extract pure in-memory code generation into `sofi-codegen` (`0.1.0`) and checked file staging/watches into `sofi-fs` (`0.1.0`), and add `Codegen::quiet()`
- **maud:** Add experimental local `maud::Render` components (`#[component]`, `kit-*` tags, `.foo[cond]`, `attrs: Attrs`) behind `experimental-components`
- **maud:** Validate `hx-*` attribute names and `hx-swap` literals (`hx_swap!`, `HxSwap`) behind `experimental-htmx`, qualify `bind_maud!`, and emit a `whenDefined` FOUC guard from `bundle_head_markup()`
- **cli:** Look up `SOFIxxxx` diagnostics offline with `sofi explain` (`--list`, `--format json`)

### Fixes

- **build:** Bound scanned text inputs to 64 MiB, keep selected components on `--used` scan errors, and refuse symlinks, missing `package.json` archives and unreadable outputs
- **codegen:** Format standalone module layouts in one `rustfmt` batch, parse kit schemas lazily in `maud-macro`, and escape reserved slot/attribute names
- **types:** Match JavaScript number semantics in TypeScript literal/template types, resolve JSX/TSX and cyclic `export *` declarations, and bound template-literal backtracking
- **cli:** Freeze planned module selections across `vendor`/`sync`, expand `.npmrc` tokens once, and report vendor-only configuration errors

## [0.5.0] - 2026-12-10

### Features

- **maud:** Write manifest-checked custom elements directly in Maud templates with the optional `maud-macro` feature

## [0.4.0] - 2026-12-10

### Features

- **build:** Generate bindings and embed JS and CSS from local or pinned packages during `cargo build`. Use `sofi init --build-rs` to configure the build script
- **codegen:** Use typed CSS variables and theme classes from bundled stylesheets
- **cli:** Scaffold a runnable Axum, Maud and htmx app with `sofi new`
- **axum:** Serve embedded assets with the generated router and reload development pages when the server restarts
- **maud:** Load the module from `sofi sync --bundle` with `bundle_head_markup()` instead of passing tags or a bundle filename

## [0.3.0] - 2026-12-09

### Breaking

- **build:** Upgrade to Rust 1.96 or later; enable the `tooling` feature for `sofi::lint` and `sofi::diff`
- **codegen:** Pass `--meta` to keep reflection metadata in generated server bindings

### Features

- **cli:** Run `sofi sync` to fetch, vendor and generate together; use `--used` to keep only used components or `--check` to detect drift
- **cli:** Bundle and minify reachable JavaScript with Oxc using `--bundle`, without installing Node.js
- **codegen:** Generate Askama bindings and pass optional values directly to server-side attribute setters

### Fixes

- **codegen:** Resolve declarations re-exported from package-root barrels and avoid duplicated `dist/` prefixes in script paths

## [0.2.0] - 2026-12-08

### Breaking

- **codegen:** Project callback arrays and mixed host unions such as `Date | (() => void)` to `wasm_bindgen::JsValue` in Leptos and Dioxus
- **core:** Seal `Registry` and `Packument` behind `new(...)`, batch shell requests in `Round::Requests`, and report structured `RegistryError`, `AdvisoryRecord`, and `Report::effects`

### Features

- **cli:** Configure default, named, and scope-specific npm registries with per-registry TLS settings and `sofi registry` commands
- **cli:** Fetch registry metadata, advisories, and tarballs concurrently over keep-alive connections
- **sofi:** Expose `custom_data`, `diff`, `lint`, `PackagePath`, and `PackageDir::store`

### Fixes

- **codegen:** Support `[...T]` tuple spreads and `C ? T : F` conditional types, and gate Leptos `mounted_ref` helpers by element feature
- **cli:** Align generated import maps with vendored package exports, commit file updates atomically, and isolate single-file outputs
- **cli:** Trust OS certificates, honor nested registry TLS settings, and improve auth, `dist.shasum`, and Cargo metadata diagnostics

## [0.1.0] - 2026-12-03

### Features

- **codegen:** Generate typed HTML, Maud, Leptos, and Dioxus bindings from `custom-elements.json` and `.d.ts` files
- **codegen:** Emit union enums, slots, CSS parts and custom properties, event detail readers, `bind_value` props, and mounted handles
- **codegen:** Support `file`, `modules`, and per-tag `features` layouts, tag filtering, renaming, prefix stripping, and HTML/CSS custom data
- **build:** Add `sofi::Elements`, `sofi::Codegen`, `sofi::reconcile`, and `sofi::build()` for `build.rs` codegen
- **cli:** Add `init`, `add`, `update`, `remove`, `prune`, `pins`, `why`, `fetch`, and `vendor` with SHA-512 pins and `.npmrc` tokens
- **cli:** Add `lint`, `diff`, `outdated`, `audit`, `--format json`, `completions`, and `man`

[Unreleased]: https://github.com/easymikey/sofi/compare/v0.8.0...HEAD
[0.8.0]: https://github.com/easymikey/sofi/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/easymikey/sofi/compare/v0.6.1...v0.7.0
[0.6.1]: https://github.com/easymikey/sofi/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/easymikey/sofi/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/easymikey/sofi/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/easymikey/sofi/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/easymikey/sofi/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/easymikey/sofi/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/easymikey/sofi/releases/tag/v0.1.0
