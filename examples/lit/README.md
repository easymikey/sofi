# Lit

Click **+** on the first counter to increase it by two. Click **Close** on the second card to remove it. The JavaScript and manifest live in `ui/`. See [lit-htmx](../lit-htmx/) for server-rendered updates.

From this directory, fetch the packages pinned in `sofi.lock` and start the server:

```sh
cargo install --locked --path ../../crates/sofi-cli
sofi fetch
cargo run --locked
```

Open <http://127.0.0.1:3000/>. Set `PORT` to change the port. `build.rs` generates Maud bindings and bundles JavaScript in `OUT_DIR`. Axum serves the embedded assets via `slay::router()`.
