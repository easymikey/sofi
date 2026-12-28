<div align="center">
  <h1>Sofi</h1>
  <img src="https://raw.githubusercontent.com/easymikey/sofi/main/assets/sofi-logo.png" alt="Sofi in a satin jacket" width="240">
  <p><em>High fashion. Strict types.</em></p>
  <p>
    <a href="docs/guides/axum-maud-htmx.md">Axum + Maud + HTMX playbook</a> ·
    <a href="docs/guides/for-react-devs.md">For React developers</a> ·
    <a href="docs/getting-started.md">Get started</a> ·
    <a href="docs/index.md">Docs</a> ·
    <a href="examples/">Examples</a> ·
    <a href="docs/reference/cli.md">CLI Reference</a>
  </p>

[![crates.io](https://img.shields.io/crates/v/sofi.svg)](https://crates.io/crates/sofi)
[![docs.rs](https://docs.rs/sofi/badge.svg)](https://docs.rs/sofi)
[![MSRV 1.96+](https://img.shields.io/badge/MSRV-1.96%2B-blue)](Cargo.toml)
[![License: MIT OR Apache-2.0](https://img.shields.io/crates/l/sofi.svg)](LICENSE-MIT)

</div>

**Sofi** turns a Web Component library's `custom-elements.json` and TypeScript declarations (`.d.ts`) into type-checked Rust bindings and self-contained browser bundles. Stitch native HTML, design-system Web Components, and your own Rust components together in Maud templates — or generate bindings for Leptos, Dioxus, and HTML.

> Less `package.json`. More `Cargo.toml`.

## Features

- 🦀 **Rust-first.** Build local components with zero Node.js, npm, or `build.rs` ceremony.
- 🧩 **Web Components.** Bind any design system from its `custom-elements.json` and `.d.ts` declarations across Maud, Leptos, Dioxus, and HTML.
- 🛠️ **Own components.** Describe props with `#[derive(Props)]`, turn Rust functions into `kit-*` / `*-kit-*` / `*-ui-*` tags with `#[component]`, and bind schemas in one line with `sofi::ui!(htmx)`.
- 🔒 **Type-level safety.** Sofi checks tag names, attributes, and slots against the manifest at compile time while Rust enforces every property and enum type.
- ⚡ **HTMX.** Opt into strict compile-time validation for `hx-*` names, `hx-swap`, `hx-target`, `hx-trigger`, `hx-boost`, `hx-sync`, and `data-*` allowlists per template or module.
- 🖍️ **Styles & tokens.** Use generated CSS custom-property tokens (`ui::tokens::*`), themes (`ui::Theme`), and type-checked inline styles right inside templates.
- 📦 **Packages in `Cargo.toml`.** Declare npm or local libraries under `[package.metadata.sofi]` with transitive `sha512` pins in `sofi.lock` and `SOFI_REGISTRY_TOKEN` authentication.
- 🌳 **Selective bundling.** Bundle only used components and their reachable ESM graph with `@__PURE__` dead-code elimination, Lit ``css`...` `` minification, and JS/CSS size budgets.
- 🔄 **Cargo build & Axum delivery.** From `build.rs`, Sofi reads `Cargo.toml` and `sofi.lock`, auto-fetches missing pins, generates Rust bindings, and serves pre-compressed `.gz` bundles, CSS, and deferred scripts via `ui::assets_router()`, `ui::bundle_head_markup()`, and `ui::scripts_markup()`.
- ✨ **rust-analyzer.** Autocomplete custom-element tags, attributes, and values as you type inside `html!`.
- 🔍 **Project checks.** Catch unknown tags with [`sofi lint`](docs/reference/cli.md#sofi-lint), inspect breaking manifest changes with [`sofi diff`](docs/reference/cli.md#sofi-diff), and guard CI with `sofi sync --check`.

## Installation

Install a prebuilt binary with [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall):

```sh
cargo binstall sofi-cli
```

Or build from source (requires Rust 1.96 or later):

```sh
cargo install --locked sofi-cli
```

## Quick example

In the [Axum starter](crates/sofi-cli/starter/src/main.rs), clicking **Request a notice** swaps in a server-rendered `starter-notice` fragment via htmx:

<!-- starter-example -->
```rust
sofi::ui!(htmx);
use ui::prelude::*;

async fn notice() -> Markup {
    html! {
        starter-notice { "Hello from Axum!" }
    }
}
```

`sofi::ui!(htmx);` binds the generated schema in `OUT_DIR/ui.rs` with [strict HTMX checks](docs/guides/backends.md#strict-htmx-attribute-checking) enabled (use `sofi::ui!(pub htmx);` for a shared workspace UI crate, `sofi::include_ui!` for multiple kits, or `use sofi::prelude::*;` for native HTML and local `kit-*` / `*-kit-*` / `*-ui-*` components without a manifest).

## Configuration in `Cargo.toml` and `sofi.lock`

```toml
[package.metadata.sofi]
registry = "https://registry.npmjs.org/"

[package.metadata.sofi.build]
budget = { js = "75 KB", css = "55 KB" }

[package.metadata.sofi.dependencies]
"@shoelace-style/shoelace" = "2.20.1"
"htmx.org" = "2.0.11"
```

```rust
// build.rs
fn main() -> Result<(), sofi::build::BuildError> {
    sofi::build::sync_used_bundle_axum()
}
```

`sofi add`, `sofi update`, `sofi remove`, and `sofi prune` write resolved transitive versions and `sha512` checksums to `sofi.lock` beside `Cargo.toml`. Sofi infers CSS and minified browser scripts from `package.json`, auto-fetches missing pins during online `cargo build` / `cargo run`, and serves them from memory via `ui::bundle_head_markup()`, `ui::scripts_markup()`, and `ui::assets_router()`. See the [Axum + Maud + HTMX drop-in playbook](docs/guides/axum-maud-htmx.md), [Sofi for React & TypeScript developers](docs/guides/for-react-devs.md), [Cargo.toml and sofi.lock guide](docs/guides/cargo-toml.md), and [Cargo bundling guide](docs/guides/cargo-bundle.md).

## Core commands

- `sofi new` scaffolds a runnable Axum + Maud + htmx app; `sofi init --build-rs` wires Sofi into an existing project.
- `sofi add`, `sofi update`, `sofi remove`, and `sofi prune` manage npm or local packages and update `sofi.lock`.
- `sofi fetch` populates the local integrity cache ahead of `--offline` or CI builds.
- `sofi gen` and `sofi sync` write checked-in Rust bindings and vendored assets (`--used`, `--bundle`, `--check`).
- `sofi lint` and `sofi diff` check template tags and compare `custom-elements.json` releases.

See the [CLI reference](docs/reference/cli.md) for all commands and flags.

## Feature flags

| Feature | Enables |
| --- | --- |
| `default` | `maud-macro` (or `pretty` and `packages` for `build.rs` usage when `default-features = false` is omitted) |
| `codegen` | HTML builders, import maps, and script tags |
| `maud` | Generate Maud bindings and typed template schemas in `build.rs` |
| `maud-macro` | `html!`, `ui!`, `include_ui!`, `bind_maud!`, `#[component]`, and `#[derive(Props)]` |
| `htmx` | Compile-time checks for `hx-*` names, `hx-swap`, `hx-target`, `hx-trigger`, `hx-boost`, `hx-sync`, and `data-*` allowlists |
| `leptos` | Typed `view!` components, signals, and events |
| `dioxus` | Typed `rsx!` components, signals, and events |
| `pretty` | Formatted Rust, `Codegen::modules`, and `Codegen::features` |
| `packages` | Package, `Cargo.toml` metadata, `sofi.lock`, and `sofi.toml` loading |
| `build` | Oxc ESM bundling, Lit CSS minification, size budgets, and embedded assets |
| `axum` | `build` plus an Axum router with `.gz` pre-compression, `ETag`/`304`, and dev reload |
| `tooling` | Linting, diffs, editor custom data, and unused component detection |

## Examples

- [Document search with typed `Props`, a Web Component, and htmx](examples/document-search/README.md)
- [Local Maud components and htmx](examples/lit-htmx/README.md)
- [All examples](examples/) (Shoelace, Lit, Lion, Material Web, Web Awesome)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
