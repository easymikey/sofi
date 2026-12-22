# Getting started

Render a Shoelace button with Maud. Requires Rust 1.96 or later.

## Set up the project

```sh
cargo binstall sofi-cli
# or build from source: cargo install --locked sofi-cli
cargo new demo
cd demo
cargo add maud@0.27
```

Add Shoelace with the Maud backend, generate `src/shoelace.rs`, and vendor the JavaScript:

```sh
sofi add '@shoelace-style/shoelace@^2' --backend maud --output src/shoelace.rs
sofi gen
sofi vendor static/vendor
```

## Render a button

Replace `src/main.rs` with the following code. The import map must precede the module scripts.

```rust
mod shoelace;

use maud::{DOCTYPE, Markup, html};
use shoelace::{SlButton, SlButtonVariant, Tag, import_map_markup, script_tags_markup};

fn page() -> Markup {
    html! {
        (DOCTYPE)
        html {
            head {
                (import_map_markup())
                (script_tags_markup(&[Tag::SlButton]))
            }
            body {
                (SlButton::new().variant(SlButtonVariant::Primary).children(html! { "Save" }))
            }
        }
    }
}

fn main() {
    println!("{}", page().into_string());
}
```

Render the HTML:

```sh
cargo run > page.html
```

`page.html` contains `<sl-button variant="primary">Save</sl-button>` along with the import map and module script for `@shoelace-style/shoelace`.

## Load the component in a browser

Serve `page.html` over HTTP and mount `static/vendor` at `/vendor` on the same origin. See the [Maud and htmx example](../examples/lit-htmx/README.md) for a working Axum server.
