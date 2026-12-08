<h1 align="center">sofi</h1>

<p align="center"><img src="https://raw.githubusercontent.com/easymikey/sofi/main/assets/sofi-lighthouse.svg" alt="A pixel crab peeks into a retro browser beside a lighthouse drawing" width="560"></p>

<p align="center"><a href="https://github.com/easymikey/sofi/blob/main/docs/getting-started.md">Get started</a> · <a href="https://github.com/easymikey/sofi/blob/main/docs/index.md">Docs</a> · <a href="https://github.com/easymikey/sofi/tree/main/examples">Examples</a></p>

<div align="center">

[![crates.io](https://img.shields.io/crates/v/sofi.svg)](https://crates.io/crates/sofi)
[![docs.rs](https://docs.rs/sofi/badge.svg)](https://docs.rs/sofi)
[![MSRV 1.88+](https://img.shields.io/badge/MSRV-1.88%2B-blue)](Cargo.toml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

</div>

sofi generates typed Rust bindings from a Custom Elements Manifest (`custom-elements.json`).

## Features

- 🧩 **Typed web components.** Generate bindings for HTML, Maud, Leptos, or Dioxus.
- 🔄 **Automatic regeneration.** Regenerate bindings from `build.rs` when the manifest changes.
- 📦 **Local JavaScript.** Pin packages from [multiple npm registries](docs/guides/packages.md#configure-npm-registries) or use a local folder. Vendor the JavaScript and load it with the generated import map.
- 🔍 **Markup and upgrade checks.** Lint HTML and Maud against the manifest and preview changes before updating a library.

## Quick start

Install the CLI with Rust 1.100 or later and generate Maud bindings from a manifest:

```sh
cargo install sofi-cli
sofi gen --manifest custom-elements.json --backend maud -o src/shoelace.rs
```

For build scripts, see [build.rs regeneration](docs/guides/backends.md#regenerate-from-buildrs).

Include `mod shoelace;` in your crate and render elements inside `maud::html!`:

```rust
use shoelace::{SlButton, SlButtonVariant};

fn save_button() -> maud::Markup {
    maud::html! {
        (SlButton::new().variant(SlButtonVariant::Primary).children(maud::html! { "Save" }))
    }
}
```

See [the getting-started guide](docs/getting-started.md) for a walkthrough with `sofi add` and `sofi vendor`.

## Feature flags

The `sofi` library crate exposes these feature flags:

| Feature     | Enables                                                                         |
| ----------- | ------------------------------------------------------------------------------- |
| _(default)_ | Dependency-free HTML element builders (`Display`, `import_map`, `script_tags`). |
| `maud`      | `maud::Render` implementations and markup helpers.                              |
| `leptos`    | Typed `view!` components, reactive signal bindings, and custom event callbacks. |
| `dioxus`    | Typed `rsx!` components, signal bindings, and custom event callbacks.           |

## Examples

- [Maud and htmx](examples/lit-htmx/README.md) appends a server-rendered card when you click **Add card**.
- [All examples](examples/)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
