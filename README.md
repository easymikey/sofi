<h1 align="center">sofi</h1>

<p align="center"><img src="https://raw.githubusercontent.com/easymikey/sofi/main/assets/sofi-lighthouse.svg" alt="A pixel crab peeks into a retro browser beside a lighthouse drawing" width="560"></p>

<p align="center"><a href="https://github.com/easymikey/sofi/blob/main/docs/getting-started.md">Get started</a> · <a href="https://github.com/easymikey/sofi/blob/main/docs/index.md">Docs</a> · <a href="https://github.com/easymikey/sofi/tree/main/examples">Examples</a></p>

<div align="center">

[![crates.io](https://img.shields.io/crates/v/sofi.svg)](https://crates.io/crates/sofi)
[![docs.rs](https://docs.rs/sofi/badge.svg)](https://docs.rs/sofi)
[![MSRV 1.96+](https://img.shields.io/badge/MSRV-1.96%2B-blue)](Cargo.toml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

</div>

sofi generates typed Rust bindings from a Custom Elements Manifest (`custom-elements.json`).

## Features

- 🧩 **Typed web components.** Generate bindings for HTML, Maud, Askama, Leptos, or Dioxus. Server-rendered output stays small: reflection metadata is opt-in.
- 🔄 **Automatic regeneration.** Regenerate bindings from `build.rs` when the manifest changes.
- 📦 **Local JavaScript.** Pin packages from [multiple npm registries](docs/guides/packages.md#configure-npm-registries) or use a local folder. Vendor the JavaScript and load it with the generated import map.
- 🌲 **One command, only what you use.** `sofi sync` fetches, scans your sources for the components you render, vendors or bundles just their JavaScript, and regenerates the bindings. No Node needed.
- 🔍 **Markup and upgrade checks.** Lint HTML and Maud against the manifest and preview changes before updating a library.

## Quick start

With Rust 1.96 or later, install the CLI from crates.io and scaffold a typed Axum + Maud + htmx app:

```sh
cargo install --locked sofi-cli
sofi new my-app
cd my-app
cargo run
```

For an existing project, follow the [manifest and package walkthrough](docs/getting-started.md).

Open <http://127.0.0.1:3000> and click **Request a notice**. The server renders a `starter-notice` fragment; htmx swaps it into the page. In the generated app, the binding targets the kit inside the bundle, not the shared bundle module:

<!-- starter-example -->
```rust
mod ui {
    include!(concat!(env!("OUT_DIR"), "/ui.rs"));
    sofi::bind_maud!(crate::ui::lib_starter_kit);
}

async fn notice() -> maud::Markup {
    ui::html! {
        starter-notice style=(format!("color: {}", ui::tokens::NOTICE_COLOR)) { "Hello from Axum!" }
    }
}
```

The starter enables only `maud-macro` on the normal Sofi dependency. Its build dependency uses `maud` to generate the kit schema and `axum` for `ui::assets_router()`. Maud's own `axum` feature lets handlers return markup. It calls `(ui::bundle_head_markup())` once in the page head. Cargo builds and embeds the local kit and htmx; no npm, CDN or `sofi fetch` is needed. Run `cargo test` to check the routes. Use `sofi init` for an existing app. See [typed Maud templates](docs/guides/backends.md#typed-maud-templates) for other kit layouts.

For direct manifest codegen, see [build.rs regeneration](docs/guides/backends.md#regenerate-from-buildrs). For CLI-driven vendoring and bundling, see the [`sofi sync` reference](docs/reference/cli.md#sofi-sync).

## Feature flags

The `sofi` library crate exposes these feature flags:

| Feature     | Enables                                                                              |
| ----------- | ------------------------------------------------------------------------------------ |
| `default` | Enables `pretty` and `packages`. Both include `codegen`. |
| `codegen` | Generates HTML element builders with `Display`, `import_map` and `script_tags`. Use this alone for minimal HTML generation. |
| `maud`      | Build-time Maud bindings, markup helpers and typed schema generation. |
| `maud-macro` | Template expansion only. Disable default features on the normal dependency to keep the generator out of the application. |
| `experimental-components` | Includes `maud-macro` and adds local `kit-*` components and `#[component]`. The API may change. |
| `experimental-htmx` | Includes `maud-macro` and checks `hx-*` attribute names and `hx-swap` values. The API may change. |
| `askama`    | Askama `FastWritable` and `HtmlSafe` implementations.                                |
| `leptos`    | Typed `view!` components, reactive signal bindings, and custom event callbacks.      |
| `dioxus`    | Typed `rsx!` components, signal bindings, and custom event callbacks.                |
| `pretty`    | Formatted generated code (`syn`, `prettyplease`), `Codegen::modules` and `Codegen::features`. Enable explicitly when using `build` without defaults. |
| `packages`  | Reading packages and `sofi.toml` (`toml_edit`, `tempfile`).                          |
| `build`     | Cargo-native used bundling and embedded assets. HTML is built in; enable other backends by name. |
| `axum`      | `build`, plus a generated Axum 0.8 router serving those assets from the binary.       |
| `tooling`   | Lint, diff, editor data, and used-component pruning for the CLI.                     |

## Examples

- [Maud and htmx](examples/lit-htmx/README.md) appends a server-rendered card when you click **Add card**.
- [All examples](examples/)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
