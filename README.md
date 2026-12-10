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

Install the CLI with Rust 1.96 or later (the same minimum as the libraries) and generate Maud bindings from a manifest:

```sh
cargo install sofi-cli
sofi gen --manifest custom-elements.json --backend maud -o src/shoelace.rs
```

For Cargo-only daily builds, use [the build-script bundle and embedded asset router](docs/guides/cargo-bundle.md). For direct manifest codegen, see [build.rs regeneration](docs/guides/backends.md#regenerate-from-buildrs).

Include `mod shoelace;` in your crate and render elements inside `maud::html!`:

```rust
use shoelace::{SlButton, SlButtonVariant};

fn save_button() -> maud::Markup {
    maud::html! {
        (SlButton::new().variant(SlButtonVariant::Primary).children(maud::html! { "Save" }))
    }
}
```

With a `sofi.toml`, one command keeps packages, vendored JavaScript, and bindings in sync:

```sh
sofi sync --used --bundle   # only the components your sources use, bundled into one file
sofi sync --used --bundle --check   # check those same outputs in CI
```

Start a new Axum + Maud + htmx app:

```sh
sofi new my-app
cd my-app
cargo run
```

Open <http://127.0.0.1:3000> and click **Request a notice**. The server returns a Maud fragment; htmx swaps it into the page. The fragment's typed `StarterNotice` is already in the Cargo-built module. The starter includes a tiny editable component library and htmx 2.0.10 (with its license), all served by the binary: no npm, CDN or `sofi fetch`. `cargo test` exercises the generated routes. The first Cargo build needs access to Rust dependencies. Generated manifests request the CLI’s Sofi crate version from crates.io. Before this feature is released, test a checkout with `cargo --config 'patch.crates-io.sofi.path="/absolute/path/to/sofi/crates/sofi"' run` in the generated app; published 0.3.0 does not contain the new build API. The example uses its generated theme and CSS token, and debug builds reload the browser when the server restarts. `sofi new` only creates a fresh directory; use `sofi init` in an existing project.

With bundled Maud bindings, call `(shoelace::bundle_head_markup())` once in the document head. It loads the generated module, including components used only in fragments, without listing tags. See [the bundled head example](docs/guides/backends.md#load-a-synced-bundle-with-maud).

See [the getting-started guide](docs/getting-started.md) for a walkthrough with `sofi add` and `sofi vendor`, and the [`sofi sync` reference](docs/reference/cli.md#sofi-sync) for all options.

## Feature flags

The `sofi` library crate exposes these feature flags:

| Feature     | Enables                                                                              |
| ----------- | ------------------------------------------------------------------------------------ |
| _(default)_ | HTML element builders (`Display`, `import_map`, `script_tags`), `pretty`, `packages`. |
| `maud`      | `maud::Render` implementations and markup helpers.                                   |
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
