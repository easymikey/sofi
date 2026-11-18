# lit

An axum and maud server that renders two Lit components, `my-counter` and `my-card`, with the types sofi generates from their `custom-elements.json`. The components are plain JavaScript in `ui/`, with no bundler. The page loads them in the browser from `static/vendor`, which `sofi vendor` fills, through the import map sofi generates.

```sh
cargo install sofi-cli      # or: cargo run -p sofi-cli -- from the repository root
sofi fetch
sofi vendor static/vendor
cargo run                   # http://127.0.0.1:3000, PORT changes the port
```

`sofi.toml` pins `ui` and `lit`; `build.rs` generates the Rust types into `OUT_DIR`; `src/main.rs` includes them. `lit-htmx` is the same page with htmx.
