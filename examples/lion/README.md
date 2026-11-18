# lion

An axum and maud server that renders a small sign-up screen from ten [Lion](https://lion.js.org) elements (`lion-form`, `lion-input`, `lion-input-email`, `lion-select`, `lion-textarea`, `lion-checkbox`, `lion-switch`, `lion-button-submit`, `lion-button-reset`, `lion-progress-indicator`), with the types sofi generates from the `custom-elements.json` of `@lion/ui` on the npm registry. The page loads the components in the browser from `static/vendor`, which `sofi vendor` fills, through the import map sofi generates.

```sh
cargo install sofi-cli      # or: cargo run -p sofi-cli -- from the repository root
sofi fetch
sofi vendor static/vendor
cargo run                   # http://127.0.0.1:3000, PORT changes the port
```

`sofi.toml` pins `@lion/ui ^0.26` and its dependencies; `build.rs` generates the Rust types into `OUT_DIR` from the manifest `sofi vendor` copied to `static/vendor/@lion/ui@0.26.0/`, so run `sofi vendor` before `cargo build`; `src/main.rs` includes them.

Lion is unstyled and needs no theme, icon base path or font, so the page sets nothing but a body font. The whole library is generated (61 elements, a 366 KB module that builds in a few seconds); `only` would not help here, because `build.rs` does not read it.

Lion declares `label`, `name` and `help-text` as properties without attributes in its manifest, so the page sets them with `.extra(name, value)`.
