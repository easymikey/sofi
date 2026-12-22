<h1 align="center">sofi</h1>

<p align="center"><img src="https://raw.githubusercontent.com/easymikey/sofi/main/assets/sofi-lighthouse.svg" alt="A pixel crab peeks into a retro browser beside a lighthouse drawing" width="560"></p>

<p align="center"><a href="https://github.com/easymikey/sofi/blob/main/docs/getting-started.md">Get started</a> · <a href="https://github.com/easymikey/sofi/blob/main/docs/index.md">Docs</a> · <a href="https://github.com/easymikey/sofi/tree/main/examples">Examples</a></p>

<div align="center">

[![crates.io](https://img.shields.io/crates/v/sofi.svg)](https://crates.io/crates/sofi)
[![docs.rs](https://docs.rs/sofi/badge.svg)](https://docs.rs/sofi)
[![MSRV 1.96+](https://img.shields.io/badge/MSRV-1.96%2B-blue)](Cargo.toml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

</div>

sofi generates typed Rust bindings for web components from a Custom Elements Manifest (`custom-elements.json`).

Use HTML, Maud, Askama, Leptos or Dioxus. Regenerate bindings from [`build.rs`](docs/guides/backends.md#regenerate-from-buildrs) or use [`sofi sync`](docs/reference/cli.md#sofi-sync) to update bindings and JavaScript together. No Node.js required.

## Installation

Install a prebuilt binary with [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall):

```sh
cargo binstall sofi-cli
```

Or build from source (requires Rust 1.96 or later):

```sh
cargo install --locked sofi-cli
```

## Usage

Generate HTML bindings from a local manifest:

```sh
sofi gen --manifest custom-elements.json -o src/ui.rs
```

To use a package instead, [add a component library](docs/getting-started.md) from [npm or a local directory](docs/guides/packages.md).

## Maud and htmx

The [Axum starter](docs/reference/cli.md#sofi-new) renders a notice on the server. htmx inserts it into the page.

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

## Feature flags

| Feature | Enables |
| --- | --- |
| `default` | `pretty` and `packages`, both of which include `codegen` |
| `codegen` | HTML builders, import maps and script tags |
| `maud` | Generate Maud bindings and schemas in `build.rs` |
| `maud-macro` | Expand `bind_maud!` and `maud_html!` in the app |
| `askama` | Askama `FastWritable` and `HtmlSafe` implementations |
| `leptos` | Typed `view!` components, signals and events |
| `dioxus` | Typed `rsx!` components, signals and events |
| `pretty` | Formatted Rust, `Codegen::modules` and `Codegen::features` |
| `packages` | Package and `sofi.toml` loading |
| `build` | JavaScript bundling and embedded assets |
| `axum` | `build` plus an Axum router for embedded assets |
| `tooling` | Linting, diffs, editor data and unused component detection |
| `experimental-components` | Local Maud components with `#[component]`, `#[derive(Props)]` and `kit-*` tags |
| `experimental-htmx` | Compile-time checks for `hx-*` names and `hx-swap` values |

Both experimental features include `maud-macro`. Their APIs may change.

## Examples

- [Local Maud components and htmx](examples/lit-htmx/README.md)
- [All examples](examples/)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
