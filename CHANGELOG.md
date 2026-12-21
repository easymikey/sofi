# Changelog

## Unreleased

### Breaking

- **sofi:** Use `codegen.reconcile(&disk)` to preview stale module cleanup. The free `reconcile(&want, &disk)` now compares only listed files and leaves `remove` and `keep` empty. A standalone `mod.rs` never owns its siblings.
- **sofi:** With `default-features = false`, enable `codegen` for the HTML builders, `html` and `Codegen`. Add `pretty` for `Codegen::modules` and `Codegen::features`; `build` no longer enables it.
- **sofi-core:** Supply `guard_root` and `original` for `WritePolicy::Reconciled` (`None` requires a free path). Set `FileOp::Remove.original` to the observed contents or `None` for removal without a snapshot. Add `data_attributes` to `BuildConfig` literals or use `..BuildConfig::default()`.
- **sofi-core:** When driving `init --build-rs`, answer `Request::SofiVersion` by setting `Responses::sofi_version` to `Some(sofi::VERSION)`.
- **build:** Enable each non-HTML backend alongside `build` or `axum`. For typed Maud templates use `maud` on the build dependency and `maud-macro` on the normal dependency. See the [migration example](docs/guides/backends.md#typed-maud-templates).
- **build:** Bundle and registry operations now return `BundleError` instead of `String`. Match the error variants or use `Display` for messages.
- **sofi-core:** Use `Report.changes` and `FileChangeConflict` for planned file operations. Reconciliation borrows its inputs and reports `ForeignFileConflict` separately from feature conflicts.
- **codegen:** Generated `aria`, `data` and `extra` pair fields now hold boxed slices. Use `Some(pairs.into_boxed_slice())` instead of `Some(Box::new(pairs))` for a `Vec` of pairs
- **sofi-core:** Use `Arc<Release>` instead of `Rc<Release>` with `Packument` and `ResolvedRelease`. Remove `Responses::packument_memo` initializers and supply `Ok(PackumentResponse::from(json.as_str()))` instead of raw JSON in `Responses::packument`
- **sofi-core:** Move `Generate` fields `meta` and `serde` into `bindings: BindingOptions`, and `Sync` fields `used` and `bundle` into `assets: SyncAssets`. CLI flags are unchanged

### Features

- **sofi-fs:** The new filesystem crate provides bounded input reads, output snapshots, staged writes and Cargo watch paths for build scripts and the CLI.
- **sofi-codegen:** Generate Rust modules in memory from prepared elements with the HTML, Maud, Askama, Leptos and Dioxus backends. Script registration and embedded asset helpers remain available without the full engine. The existing backend entry points remain available through `sofi`.
- **macros:** Experimental, behind the `experimental-components` feature: `#[component]` turns a function into a local `maud::Render` component for `maud_html!` tags such as `kit-notice icon="lock"`. Required props are checked at build time, `#[prop(into)]`, `.foo[cond]` classes and `attrs: Attrs` forward `hx-*`/`data-*`/`aria-*` attributes. See [Local components](docs/guides/backends.md#local-components-experimental).
- **maud:** Experimental, behind the `experimental-htmx` feature: `maud_html!` validates `hx-*` attribute names and literal `hx-swap` values, including the pass-through attributes of local components. Use `hx_swap!` for allocation-free literals such as `textContent`, or parse runtime values into `HxSwap` and handle the `InvalidHxSwap` variants.
- **maud:** Experimental, behind the `experimental-components` feature: use local `maud::Render` builders as lowercase hyphenated tags in `maud_html!`, for example `kit-danger-button` for `kit::DangerButton`
- **codegen:** Use `Codegen::quiet()` to suppress manifest diagnostics and feature hints without losing Cargo watches or safety warnings. With `packages` enabled, `run()` skips feature hints already satisfied by `Cargo.toml`.
- **cli:** Look up stable `SOFIxxxx` codes offline with `sofi explain CODE` or list available diagnostics with `sofi explain --list`. Both support `--format json`. The [diagnostic index](docs/diagnostics/index.md) includes examples and suggested fixes.
- **maud:** Qualify `bind_maud!` against any crate root and emit a `customElements.whenDefined` FOUC guard from `bundle_head_markup()`.

### Performance

- **codegen:** Format standalone module layouts in a single `rustfmt` batch without `rustfmt::skip` and skip `syn::File` parsing on standalone single-file outputs.
- **maud:** Gate generator dependencies out of runtime `maud-macro` consumers and parse kit schemas lazily per referenced custom element.
- **sofi:** Index element dependencies, avoid rebuilding template prefixes and move generated files into the output without duplicating their contents.
- **sofi-core:** Accumulate validation errors in one pass and remove duplicate registry routes without repeatedly shifting the array.

### Fixes

- **cli:** `vendor` and `sync` use the planned module selection even when it is empty. Editing the configuration mid-command no longer changes that selection.
- **build:** Keep otherwise selected components on CLI `--used` scan failures. Report the failing path in Cargo builds and watch missing scan inputs.
- **cli:** Use the linked `sofi` library version for new dependencies and setup hints. `sofi --version` reports the CLI version.
- **sofi:** Do not cache truncated alias defaults. Enforce the template expansion limit for mixed boolean unions and traverse deeply nested union hints iteratively.
- **cli:** Report invalid vendor-only configuration instead of treating it as empty. Keep TOML locations without printing rejected credentials.

- **cache:** Reject archives without a regular `package.json` before publishing them so a failed download cannot block retries
- **cache:** Treat symlinks at the algorithm directory, digest directory or `package.json` as cache misses across type resolution, import maps, builds and CLI commands
- **build:** Limit individual text inputs to 64 MiB and skip binary assets when scanning templates. Oversized scan inputs disable CLI `--used` pruning and fail Cargo builds with the file path
- **build:** Validate JSON modules before bundling, preserve `__proto__` as a data property and let JavaScript parse numbers without rounding them first
- **build:** Refuse unreadable outputs and linked fingerprints instead of overwriting them
- **codegen:** Compare generated Rust files larger than 64 MiB without applying the input limit and protect concurrent staged writes to the same file
- **codegen:** Keep planned modules when directory entries differ only in case on a case-insensitive filesystem
- **codegen:** Ignore invalid CSS custom property names and drop style values ending in a backslash
- **codegen:** Escape slot names for both elements and free content and generate valid setters for slots and attributes named `this`
- **cli:** Keep both relative and package imports into nested libraries when vendoring with `--used`
- **cli:** Report unreadable generated files and invalid bundle destinations as errors rather than overwriting them or reporting drift
- **types:** Limit backtracking when matching TypeScript template literal types
- **cli:** Show available source labels and locations in text diagnostics
- **build:** Keep Maud components with spaced, commented or quoted name fragments during `--used` scans
- **build:** Avoid exponential backtracking in scan patterns with repeated `**` segments
- **types:** Stop cyclic `typeof` queries and resolve sibling exports across cyclic `export *` declarations
- **build:** Recognize escaped tags in Rust strings and keep components when `--used` cannot tokenize a Rust file
- **types:** Resolve nested TypeScript imports and preserve leading union and intersection separators when substituting type arguments
- **cli:** Resolve wildcard prereleases consistently, show shortest dependency chains and fetch missing packages during `sync --check` unless offline
- **cli:** Expand `.npmrc` variables once, preserve local package paths and report malformed `package.json` files
- **cli:** Avoid invalid Rust output names and remove generation options when switching to `build.rs`
- **types:** Use JavaScript number semantics for template types, property keys and numeric constants in enums and `as const`
- **build:** Preserve dynamic import options and phases at runtime
- **types:** Respect generic shadowing and precedence in TypeScript type text
- **types:** Resolve JSX and TSX declaration imports and watch missing mapped declarations inside package boundaries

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

[0.5.0]: https://github.com/easymikey/sofi/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/easymikey/sofi/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/easymikey/sofi/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/easymikey/sofi/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/easymikey/sofi/releases/tag/v0.1.0
