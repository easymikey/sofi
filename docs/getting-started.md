# Render a typed button

Start with the [local kit](../examples/cli-build/). From the repository root:

```sh
cargo build --locked -p sofi-cli
PATH="$PWD/target/debug:$PATH" cargo run --locked --manifest-path examples/cli-build/Cargo.toml
```

The example's `sofi.toml` points to a local package. Cargo runs `build.rs` and
`sofi::slay!()` loads the resulting `ui.rs`. In `src/main.rs` change the label in
`html! { x-button { "Save" } }` and run again. A misspelt kit tag produces a
compile-time diagnostic.

For [local Rust components](guides/backends.md) you only need the runtime
dependency. For registry packages see [package setup](guides/packages.md).
To serve assets from a web server, follow the [Axum guide](guides/axum-maud-htmx.md).
