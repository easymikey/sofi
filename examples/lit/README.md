# lit

An axum and maud server that renders two Lit components, `my-counter` and `my-card`, with the types sofi generates from their `custom-elements.json`. The components are plain JavaScript in `ui/`, with no bundler. The page loads them in the browser from `static/vendor`, which `sofi vendor` fills, through the import map sofi generates.

From the repository root, run:

```sh
cargo run -p sofi-cli -- fetch --config examples/lit/sofi.toml
cargo run -p sofi-cli -- vendor examples/lit/static/vendor --config examples/lit/sofi.toml
cargo run --manifest-path examples/lit/Cargo.toml
```

Open <http://127.0.0.1:3000> and click **+** on the **Clicks** counter. Its count should increase by two. To use another port, set `PORT` on the last command.

`sofi.toml` uses the local `ui/` package and pins Lit and its dependencies; `build.rs` generates the Rust types into `OUT_DIR`; `src/main.rs` includes them. `lit-htmx` is the same page with htmx.
