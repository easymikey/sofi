# Shoelace

Click **Save** to submit the profile form. The demo displays a confirmation without sending or storing the values. `sofi.toml` selects the components and the light theme stylesheet.

From this directory, fetch the packages pinned in `sofi.lock` and start the server:

```sh
cargo install --locked --path ../../crates/sofi-cli
sofi fetch
cargo run --locked
```

Open <http://127.0.0.1:3000/>. Set `PORT` to change the port. `build.rs` generates Maud bindings and bundles JavaScript in `OUT_DIR`. Axum serves the embedded assets via `slay::router()`.
