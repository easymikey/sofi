# Lit + htmx

Click **Add card** to post to `/cards`. Axum renders a [Lit card](../lit/ui/) and htmx appends it to `#cards`. Closing a card sends `DELETE`. The local `action-button` component forwards `hx-*` attributes to its button with `attrs=(attrs)`.

From this directory, fetch the packages pinned in `sofi.lock` and start the server:

```sh
cargo install --locked --path ../../crates/sofi-cli
sofi fetch
cargo run --locked
```

Open <http://127.0.0.1:3000/>. Set `PORT` to change the port. `build.rs` generates Maud bindings and bundles JavaScript in `OUT_DIR`. Axum serves the embedded assets via `slay::router()`.
