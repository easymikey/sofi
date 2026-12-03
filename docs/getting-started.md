# Getting started

Use Rust 1.100 or later to install the CLI with `cargo install sofi-cli`. Then create a Rust binary crate with `maud`.

```sh
cargo new demo && cd demo && cargo add maud@0.27
```

Add Shoelace with the Maud backend, generate `src/shoelace.rs`, and vendor the JavaScript:

```sh
sofi add '@shoelace-style/shoelace@^2' --backend maud --output src/shoelace.rs
sofi gen
sofi vendor static/vendor
```

Replace `src/main.rs` to put the import map before the module scripts and render `SlButton`:

```rust
#[allow(dead_code)]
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

To load the custom element in a browser, serve `page.html` over HTTP and mount `static/vendor` at `/vendor` on the same origin. See the [Maud + htmx example](../examples/lit-htmx/README.md) for a complete Axum server.
