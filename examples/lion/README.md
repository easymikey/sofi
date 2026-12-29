# Lion

Try the sign-up form. Lion exposes `label`, `name` and `help-text` as properties without manifest attributes, so the form sets them with `.extra(name, value)`.

From this directory, fetch the packages pinned in `sofi.lock` and start the server:

```sh
cargo install --locked --path ../../crates/sofi-cli
sofi fetch
cargo run --locked
```

Open <http://127.0.0.1:3000/>. Set `PORT` to change the port. `build.rs` generates Maud bindings and bundles JavaScript in `OUT_DIR`. Axum serves the embedded assets via `slay::router()`.
