# Local Maud components and htmx

Click **Add card** to post to `/cards`. Axum renders a [Lit card](../lit/ui/) and htmx appends it to `#cards`. Closing a card sends `DELETE` and removes it.

## Local components

`#[sofi::component]` is included by default. It generates `kit::Action` for `kit::action`, mapped to the `kit-action` tag. The `label` prop is required, and `attrs.apply` forwards attributes to the button.

```rust
mod kit {
    use sofi::prelude::*;

    #[component]
    pub fn action(label: &str, attrs: Attrs) -> Markup {
        attrs.apply(html! { button type="button" { (label) } })
    }
}
```

## Checked htmx attributes

With the `htmx` feature and `sofi::include_ui!(crate::ui, "/elements.rs", htmx)`, the compiler validates `hx-*` attribute names and `hx-swap` literals. The [page handler](src/main.rs) uses a typed swap:

```rust
use crate::ui::prelude::*;

let append = hx_swap!("beforeend");
html! {
    kit-action label="Add card" hx-post="/cards" hx-target="#cards" hx-swap=(append);
}
```

For a runtime value, call `value.parse::<sofi::HxSwap>()?` before rendering.

## Run

[Cargo.toml](Cargo.toml) enables `maud` for schema generation in `build.rs` and `htmx` for the app (`htmx` includes `maud-macro`).

Run `cargo check` in this directory to check the Rust code without browser assets. To run the app, vendor htmx 2.0.11 alongside the Lit modules:

```sh
cargo install --locked --path ../../crates/sofi-cli
sofi fetch
sofi vendor static/vendor
cargo run --locked          # http://127.0.0.1:3000, override with PORT
```

The server keeps no state; the next card id is a counter in memory.
