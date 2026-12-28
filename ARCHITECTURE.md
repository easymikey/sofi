# Sofi Architecture

Sofi turns Custom Elements Manifests (`custom-elements.json`), TypeScript declarations (`.d.ts`), and `package.json` metadata into type-checked Rust bindings and self-contained browser bundles.

Outputs follow a single-owner rule: the CLI (`sofi gen`, `sofi sync`) writes committed project source files and vendor directories, whereas `build.rs` (`sofi::build` or `sofi::cli_build`) writes exclusively under Cargo's `OUT_DIR`. Both paths share the same element model and Rust code generator.

## Crate DAG & Architectural Boundaries

Arrows show direct dependencies inside `crates/`, including optional features and excluding dev-dependencies. Module paths below are relative to `crates/`.

```text
sofi-cli     -> sofi, sofi-core
sofi         -> sofi-codegen, sofi-core, sofi-macros, sofi-types
sofi-codegen -> sofi-types
sofi-core    -> sofi-types
sofi-macros  -> sofi-types
sofi-types   -> (empty)
```

- `sofi-types` (`#![no_std]` + `alloc` by default, with optional `model` and `htmx` features): validated domain primitives including package names (`package_name`), semver ranges (`range`), `sha512` integrity pins (`integrity`, `pin`), registry URLs (`registry_url`), `package.json` export and asset inference (`package_json`, `exports`), HTMX attribute grammar (`htmx`), reconciliation plans (`reconcile`), and typed diagnostics (`codegen`, `lint`, `error`).
- `sofi-core` (Functional Core): pure command planning (`Plan<T, S>`), version resolution (`resolve`), `Cargo.toml` (`[package.metadata.sofi]`) and external `sofi.lock` editing (`config`), and scoped registry routing and auth (`npmrc`, `registry`) supporting `SOFI_REGISTRY_TOKEN`, `SOFI_REGISTRY_AUTH`, `SOFI_REGISTRIES_<NAME>_*`, and `.npmrc`. Performs zero filesystem, process, clock, or network calls.
- `sofi-codegen`: pure in-memory code generation (`engine::PreparedModule` -> `engine::Generated`) across `Html`, `Maud`, `TypedMaud`, `Leptos`, and `Dioxus` backends, plus static asset tables, `bundle_head_markup()`, `scripts_markup()`, and an optional Axum `assets_router()` (`assets`, `scripts`, `backend`, `maud`, `leptos`, `dioxus`).
- `sofi-macros`: compile-time `html!` (`lower_maud`), `#[component]`, and `#[derive(Props)]` proc-macros, `TypedMaud` validation for tags, attributes, slots, and HTMX values (`schema`, `attribute`, `htmx`), `kit-*` / `*-kit-*` / `*-ui-*` local component lowering (`local`), and cross-crate `sofi::ui!(pub)` export hygiene (`export_ui_html`).
- `sofi`: public library facade, CEM + TypeScript loader and evaluator (`manifest`, `model`), template usage scanner (`used`), Oxc-based ESM bundler and Lit ``css`...` `` minifier (`build::bundle`), build-time `.gz` asset emitter (`build::emit`, `emit_axum_bundle`), bounded file and staging adapters (`sofi/src/files/{bounded,output,stage,watch}.rs`, exposed narrowly to `sofi-cli` via `sofi::cli_files` and `sofi::absent_watch_path`), and Cargo build-script adapters (`sofi/src/build`, `sofi/src/build_host.rs`, `sofi/src/cli_build.rs`).
- `sofi-cli` (Imperative Shell): `clap` CLI (`cli`), `ureq` keep-alive HTTP pool (`shell/http.rs`), tarball verification and cache extraction (`shell/archive.rs`), `miette` diagnostic rendering (`presentation.rs`, `render.rs`), atomic commits (`shell/commit.rs`), and `sofi build` (`build.rs`).

`sofi/src/files` enforces a 64 MiB cap on text inputs, snapshots output state without retaining user text, and performs safe replacement. Before renaming or cleaning up a temporary file on `Drop`, Sofi checks that the target path is a regular file; on Unix it also checks device and inode numbers. Non-Unix platforms cannot detect replacement by another regular file, and a TOCTOU window exists between inspection and operation on any platform, so build and output directories must remain trusted during writes.

Architectural invariants are verified by [tests/architecture.rs](tests/architecture.rs) and per-crate `clippy.toml` files. Together they enforce the 6-crate dependency DAG, forbid `#[allow]` and `#[expect]` in hand-written workspace sources, ban implicit `super::` and `crate::*::*` glob imports, verify 1-to-1 `SOFIxxxx` diagnostic catalog coverage ([tests/architecture/diagnostics.rs](tests/architecture/diagnostics.rs)), isolate `sofi-core` submodules from `crate::command`, and enforce per-module AST boundaries inside `sofi` (`sofi/src/files/{bounded,output,stage,watch}.rs` for raw `std::fs` / `Path` probes and `sofi/src/build_host.rs` + `sofi/src/cli_build.rs` for process-host access) alongside crate-level `clippy.toml` restrictions on `sofi-cli`, `sofi`, and `sofi-test-common`.

## Command Execution (`Plan<T, S>` Replay Loop)

Commands in `sofi-core/src/command/` build typed `Plan<T, S>` pipelines where `T` is the current state and `S` is a sealed phantom stage in `sofi-core/src/plan/stage.rs`. Linear stage transitions (`Start` -> `Configured` -> `Loaded` -> `Resolved` -> `Audited` -> `Fetched` -> `GeneratorAnswered` -> `Reported`, with intermediate answer stages `Read<S>`, `Listed<S>`, `CopyChecked<S>`, and `Cached<S>`) and stage marker traits (`Unstarted`, `Unresolved`, `Unaudited`, `Unfetched`, `BeforeGenerator`, `Settled`) enforce effect ordering at compile time.

`sofi-cli` drives `sofi_core::execute(command, &responses, verbosity)` in a loop, accumulating `Responses` across rounds:

1. On `Round::Requests { requests, events }`, the shell prints only newly appended events (since deterministic replay re-emits earlier events), executes the requested file, cache, HTTP, or generator operations, appends the answers to `Responses`, and calls `execute` again.
2. On `Round::Done { result, events, .. }`, the shell prints remaining events and either commits `Report` (`FileChanges`) atomically or renders the error via `miette`.

## Bindings, Bundling, and Cargo Build Lifecycle

1. **Manifest & TypeScript loading**: `sofi/src/plan/elements.rs` reads `custom-elements.json`, `.d.ts` declarations, token CSS, and `package.json` metadata. `sofi/src/manifest/` resolves the external superclass and mixin inheritance closure across files and cached packages, while `sofi/src/model/eval/` runs a step- and depth-bounded Oxc arena evaluator (`MAX_EVAL_STEPS`, `MAX_EVAL_DEPTH`) for unions, conditional and mapped types, template literals, and JSON shapes. Tag filtering (`only`, `except`) and `rename` rules produce a validated `Selection`.
2. **Code generation & compile-time checking**: `sofi-codegen` lowers `PreparedModule` to `Generated` in memory for `Html`, `Maud`, `TypedMaud`, `Leptos`, or `Dioxus` without touching disk. For `TypedMaud`, `sofi-macros` validates tag names, attributes, slots, local components, and HTMX values when compiling the consumer crate. For CLI-managed source generation, `sofi/src/plan/placement.rs` resolves module file placement.
3. **Used-component ESM bundling & Cargo `OUT_DIR` caching**: `sofi/src/build/` (`project.rs`, `catalog.rs`, `bundle/`, `emit.rs`, `digests.rs`) scans the consumer's Rust and HTML sources (`sofi/src/used.rs`) for component mentions, traces ESM imports from the matched packages, prunes unused exports using `package.json` `sideEffects` metadata and `/* @__PURE__ */` annotations for `oxc_minifier` cascade dead-code elimination, minifies Lit ``css`...` `` template literals via `css-tokenize`, and writes pre-compressed `.gz` assets for `assets_router()`.
4. **Fingerprinting & cache population**: `sofi/src/build/project.rs` and `digests.rs` compute SHA-256 input fingerprints covering `Cargo.toml`, `sofi.lock`, manifests, declarations, and scanned sources (comparing paths and content digests rather than relying on coarse filesystem timestamps) to skip redundant work in `OUT_DIR`. When pinned npm packages are absent from the local cache, `sofi/src/build_host.rs` invokes `sofi fetch` automatically unless `CARGO_NET_OFFLINE` or `SOFI_OFFLINE` enforces offline isolation.
