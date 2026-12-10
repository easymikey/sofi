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

For the released CLI, run `cargo install --locked sofi-cli` and follow the [manifest and package walkthrough](docs/getting-started.md).

With Rust 1.96 or later, try this checkout's typed Axum + Maud + htmx starter from the repository root. The Cargo override uses the same Sofi source as the CLI rather than assuming the feature is on crates.io:

```sh
cargo run --locked -p sofi-cli -- new my-app
cd my-app
printf '\n[patch.crates-io]\nsofi = { path = "../crates/sofi" }\n' >> Cargo.toml
cargo run
```

Open <http://127.0.0.1:3000> and click **Request a notice**. The server renders a `starter-notice` fragment; htmx swaps it into the page. In the generated app, the binding targets the kit inside the bundle, not the shared bundle module:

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

The starter enables `maud-macro` on **both** Sofi dependencies, `axum` on the build dependency for `ui::assets_router()`, and `axum` on Maud for returning markup from handlers. It calls `(ui::bundle_head_markup())` once in the page head. Cargo builds and embeds the local kit and htmx; no npm, CDN or `sofi fetch` is needed. Run `cargo test` to check the routes. Use `sofi init` for an existing app. See [typed Maud templates](docs/guides/backends.md#typed-maud-templates) for other kit layouts.

For direct manifest codegen, see [build.rs regeneration](docs/guides/backends.md#regenerate-from-buildrs). For CLI-driven vendoring and bundling, see the [`sofi sync` reference](docs/reference/cli.md#sofi-sync).

## Feature flags

The `sofi` library crate exposes these feature flags:

| Feature     | Enables                                                                              |
| ----------- | ------------------------------------------------------------------------------------ |
| _(default)_ | HTML element builders (`Display`, `import_map`, `script_tags`), `pretty`, `packages`. |
| `maud`      | `maud::Render` implementations and markup helpers.                                   |
| `maud-macro` | Typed custom elements inside Maud templates. |
| `askama`    | Askama `FastWritable` and `HtmlSafe` implementations.                                |
| `leptos`    | Typed `view!` components, reactive signal bindings, and custom event callbacks.      |
| `dioxus`    | Typed `rsx!` components, signal bindings, and custom event callbacks.                |
| `pretty`    | Formatted generated code (`syn`, `prettyplease`). Turn it off in `build.rs` for faster builds. |
| `packages`  | Reading packages and `sofi.toml` (`toml_edit`, `tempfile`).                          |
| `build`     | Cargo-native used bundling, all backend generators, and embedded assets.             |
| `axum`      | `build`, plus a generated Axum 0.8 router serving those assets from the binary.       |
| `tooling`   | Lint, diff, editor data, and used-component pruning for the CLI.                     |

## Examples

- [Maud and htmx](examples/lit-htmx/README.md) appends a server-rendered card when you click **Add card**.
- [All examples](examples/)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
