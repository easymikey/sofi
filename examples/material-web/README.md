# Material Web

Create a task with the Material Web form. The package has no root JavaScript entry point. Sofi resolves component modules such as `@material/web/button/filled-button.js` from the manifest. The example uses system fonts.

From this directory, fetch the packages pinned in `sofi.lock` and start the server:

```sh
cargo install --locked --path ../../crates/sofi-cli
sofi fetch
cargo run --locked
```

Open <http://127.0.0.1:3000/>. Set `PORT` to change the port. `build.rs` generates Maud bindings and bundles JavaScript in `OUT_DIR`. Axum serves the embedded assets via `slay::router()`.
