# lit-htmx

The `lit` example with htmx 2.0.11. It uses the components of `../lit/ui`. htmx is a script dependency in `sofi.toml`: `sofi vendor` copies it next to the Lit modules, so no CDN is needed. The `hx-*` attributes sit on the typed elements: `my-counter` posts its `counter-change` event, and each `my-card` sends DELETE on `card-close` and removes itself. The "Add card" button posts and appends a card.

`experimental-components` turns `kit::action` into a local `kit-action` tag. The `label` prop is required; `attrs.apply` forwards the HTMX attributes to its button. `experimental-htmx` checks the attribute names and swap styles inside `sofi::maud_html!`:

```rust
let append = sofi::hx_swap!("beforeend");
sofi::maud_html! { ui;
    kit-action label="Add card" hx-post="/cards" hx-target="#cards" hx-swap=(append);
}
```

For a swap supplied at runtime, parse it with `value.parse::<sofi::HxSwap>()?` before rendering. To check the Rust example without downloading browser assets, run `cargo check` in this directory.

```sh
cargo install sofi-cli      # or: cargo run -p sofi-cli -- from the repository root
sofi fetch
sofi vendor static/vendor
cargo run                   # http://127.0.0.1:3000, PORT changes the port
```

The server keeps no state; the next card id is a counter in memory.
