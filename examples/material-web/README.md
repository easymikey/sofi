# material-web

An axum and maud server that renders a small "New task" screen from twelve [Material Web](https://material-web.dev) elements (`md-outlined-card`, `md-outlined-text-field`, `md-outlined-select`, `md-select-option`, `md-chip-set`, `md-filter-chip`, `md-switch`, `md-slider`, `md-divider`, `md-filled-button`, `md-text-button`, `md-dialog`), with the types sofi generates from the `custom-elements.json` of `@material/web` on the npm registry. The page loads the components in the browser from `static/vendor` through the import map sofi generates.

```sh
cargo install sofi-cli      # or: cargo run -p sofi-cli -- from the repository root
sofi fetch
sofi vendor static/vendor   # copies @material/web, lit, @lit/context and tslib
cargo run                   # http://127.0.0.1:3000, PORT changes the port
```

`sofi.toml` pins `@material/web ^2` and its dependencies; `build.rs` generates the Rust types into `OUT_DIR` from the manifest in `static/vendor/@material/web@2.5.0/`, so that folder must exist before `cargo build`; `src/main.rs` includes them.

`@material/web` has no `exports`, `module`, `main` or `index.js`: its components are deep imports such as `@material/web/button/filled-button.js`, which the `@material/web/` entry of the import map serves.

Material Web needs no theme file: the default tokens are built in. The page does not load the Roboto and Material Symbols fonts, which are not in the package, so text falls back to the system font and `md-icon` is not used.

The whole library is generated (56 elements, a 335 KB module); `only` would not help here, because `build.rs` does not read it.
