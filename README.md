<div align="center">
  <h1>Sofi</h1>
  <img src="https://raw.githubusercontent.com/easymikey/sofi/main/assets/sofi-logo.png" alt="Sofi in a satin jacket" width="240">
  <p><em>High fashion. Strict types.</em></p>
  <p>
    <a href="#quick-start">Quick start</a> ·
    <a href="docs/guides/axum-maud-htmx.md">Axum + HTMX</a> ·
    <a href="docs/guides/for-react-devs.md">Coming from React</a> ·
    <a href="docs/index.md">Docs</a> ·
    <a href="examples/">Examples</a> ·
    <a href="docs/reference/cli.md">CLI</a>
  </p>

[![crates.io](https://img.shields.io/crates/v/sofi.svg)](https://crates.io/crates/sofi)
[![docs.rs](https://docs.rs/sofi/badge.svg)](https://docs.rs/sofi)
[![MSRV 1.96+](https://img.shields.io/badge/MSRV-1.96%2B-blue)](Cargo.toml)
[![License: MIT OR Apache-2.0](https://img.shields.io/crates/l/sofi.svg)](LICENSE-MIT)

</div>

**Sofi** brings typed components and compile-time HTMX checks to [Maud](https://maud.lambda.xyz/).
Render a page in Rust, then reuse its components in the HTML fragments you send
back to [HTMX](https://htmx.org/). You can mix your own Rust components with
Web Components from a design system in the same `html!` block.

> Less package.json. More Cargo.toml.

## Features

- 🦀 **Rust-first** — Render HTML and bundle browser assets without a Node.js toolchain.
- 🛠️ **Own components** — Turn a Rust function into a tag with `#[component]`. Group inputs with `#[derive(Props)]`.
- 🧩 **Web Components** — Generate Maud bindings from `custom-elements.json` and TypeScript declarations.
- 🔒 **Type-level safety** — Catch missing props, invalid attribute values and misspelled kit tags at compile time.
- ⚡ **HTMX & SSE** — Check triggers and swaps, then reuse a lazy fragment in a page and a server-sent event.
- 🖍️ **Styling** — Reference CSS tokens from Rust and write inline declarations with `style={ ... }`.
- 📦 **Locked packages** — Pin npm packages and their integrity hashes in `sofi.lock` for reproducible builds.
- 🌳 **Tree-shaken bundling** — Scan templates for the elements you use and prune unused JavaScript.
- 🔄 **Cargo & Axum integration** — Generate bindings in `build.rs` and serve embedded assets with `slay::router()`.
- ✨ **rust-analyzer ready** — Complete [tag names and attributes](docs/guides/backends.md#rust-analyzer-completions) in your editor.

## Quick start

Try the [local kit](examples/cli-build/) from the repository root. It provides
an `x-button` and needs no npm downloads.

```sh
cargo build --locked -p sofi-cli
SOFI_BIN="${CARGO_TARGET_DIR:-$PWD/target}/debug/sofi" \
  cargo run --locked --manifest-path examples/cli-build/Cargo.toml
```

Replace the example's `src/main.rs` with this and run it again. `sofi::slay!()`
loads the generated bindings from `OUT_DIR/ui.rs`. The `page-shell` tag calls
the Rust function `page_shell`, and `x-button` comes from the kit.

<!-- component-example -->
```rust
sofi::slay!();
use slay::*;

#[derive(Props)]
struct PageShellProps<'a> {
    title: &'a str,
    children: Html,
}

#[component]
fn page_shell(PageShellProps { title, children }: PageShellProps<'_>) -> Html {
    html! {
        (DOCTYPE)
        html {
            head {
                title { (title) }
                (slay::head())
                (slay::scripts())
            }
            body { main { h1 { (title) } (children) } }
        }
    }
}

fn main() {
    let page = html! {
        page-shell title="Account" {
            x-button { "Save" }
        }
    };
    println!("{}", page.into_string());
}
```

Try removing `title="Account"` to see the missing-prop diagnostic. In submodules,
import what you use, for example `use crate::slay::{Html, Props, component, html};`.
For a shared UI crate, write `sofi::slay!(pub);` there and `use acme_ui::slay::*;`
in the application.

## Install

Already using Maud? [Add Sofi to one view](docs/guides/existing-maud.md)
without changing your layout or handlers.

For Maud 0.27 with [strict HTMX checks](docs/guides/backends.md#strict-htmx-attribute-checking),
add these dependencies to `Cargo.toml`:

```toml
[dependencies]
maud = "0.27"
sofi = { version = "0.8", features = ["htmx"] }
```

For [local Rust components](docs/guides/backends.md#local-components), write
`use sofi::prelude::*;` and opt into checks with `html! { htmx; ... }`.
For a generated kit, [configure `build.rs`](docs/guides/cargo-bundle.md).
With `htmx` enabled, `sofi::slay!()` checks every bound template automatically.

For [Maud 0.28](examples/maud-028/), set `default-features = false` and
`features = ["maud-0-28"]` on the runtime and build dependencies. That feature
includes HTMX checks. For in-process generation, also enable `maud` and `build`
on the build dependency.

To install the CLI with [cargo-binstall](https://github.com/cargo-bins/cargo-binstall),
run `cargo binstall sofi-cli`. To build it from source with Rust 1.96 or later:

```sh
cargo install --locked sofi-cli
```

The CLI and code generators have [CPU requirements](ARCHITECTURE.md#build-hosts-and-runtime)
on the build host. Applications using only the template macros and HTMX do not.

## CLI workflow

Keep Rust dependencies in `Cargo.toml`. Declare component libraries in a sibling
`sofi.toml`, using paths relative to that file:

```toml
[dependencies]
"@acme/kit" = { path = "./kit" }
```

For a new project using registry packages, add dependencies in browser load order:

```sh
sofi init
sofi add htmx.org
sofi add htmx-ext-sse
sofi build
```

Commit `sofi.toml` and `sofi.lock`. On a fresh checkout, run `sofi fetch` before
building offline. Trace dependencies with `sofi why <package>`. Preview updates
with `sofi update --dry-run` and apply them with `sofi update`. Remove a direct
dependency with `sofi remove <package>`. See the [CLI reference](docs/reference/cli.md)
for all commands.

## Examples

- [Tea for two: partial rendering with HTMX and The Elm Architecture](examples/partial-rendering/)
- [Document search with typed props and a Web Component](examples/document-search/README.md)
- [Add and remove cards with Axum, Lit and HTMX](examples/lit-htmx/README.md)
- [Reuse a lazy Maud fragment in an SSE response](examples/maud-028/)
- [All examples](examples/) (Shoelace, Lit, Lion, Material Web, Web Awesome)

## Contributing & License

See the [contributing guide](CONTRIBUTING.md). Sofi is licensed under
[Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
