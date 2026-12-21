# Local Maud components and htmx

Click **Add card** to post to `/cards`. Axum renders a [Lit card](../lit/ui/) and htmx appends it to `#cards`. Closing a card sends `DELETE` and removes it.

## Local components

`experimental-components` exposes `kit::action` as `kit-action`. The `label` prop is required. `attrs.apply` forwards attributes to the button.

```rust
mod kit {
    use maud::{Markup, html};
    use sofi::components::Attrs;

    #[sofi::component]
    pub fn action(label: &str, attrs: Attrs) -> Markup {
        attrs.apply(html! { button type="button" { (label) } })
    }
}
```

## Checked htmx attributes

`experimental-htmx` checks `hx-*` names and `hx-swap` literals at compile time. The [page handler](src/main.rs) uses a typed swap:

```rust
let append = sofi::hx_swap!("beforeend");
sofi::maud_html! { ui;
    kit-action label="Add card" hx-post="/cards" hx-target="#cards" hx-swap=(append);
}
```

For a runtime value, use `value.parse::<sofi::HxSwap>()?` before rendering.

## Run

[Cargo.toml](Cargo.toml) enables `maud` for schema generation in `build.rs` and both experimental features for the app. Each includes `maud-macro`.

Run `cargo check` in this directory to check the Rust code without browser assets. To run the app, vendor htmx 2.0.11 alongside the Lit modules:

```sh
cargo install --locked --path ../../crates/sofi-cli
sofi fetch
sofi vendor static/vendor
cargo run                   # http://127.0.0.1:3000, PORT changes the port
```

The server keeps no state; the next card id is a counter in memory.
