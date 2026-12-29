# Bundle assets with Cargo

Put `sofi.toml` beside your manifest and commit the sibling `sofi.lock` for
registry packages. Run `sofi fetch` before building without network access.

## Choose the build dependency

- For the [CLI build](../../examples/cli-build/) disable Sofi's default features
  under `[build-dependencies]` and install the matching `sofi` executable.
- For an [embedded Axum build](../../examples/lit-htmx/) enable `maud` and
  `axum` on the build dependency. Cargo runs the generator in process.
- For [Maud 0.28](../../examples/maud-028/) select `maud-0-28` without default
  features on both dependencies. Add `maud` and `build` for in-process generation.
  Standalone `sofi build` checks `Cargo.lock` and `Cargo.toml` to select the
  Maud API. A project with both versions defaults to 0.27.

## Generate and serve

For Axum, use this `build.rs`:

```rust
fn main() -> Result<(), sofi::build::BuildError> {
    sofi::build::sync_axum()
}
```

Use `sync()` for plain output. Bind `OUT_DIR/ui.rs` at the crate root:

```rust
sofi::slay!();
use slay::*;
```

In submodules, import only the items you need, for example
`use crate::slay::{Html, Props, component, html};`.
Place `(slay::head())` in the head and include `(slay::scripts())`
once for deferred package scripts. Merge `slay::router()` into the Axum
router. The binary includes the assets; the deployment host needs no package cache.
For a shared UI crate, export `sofi::slay!(pub);` and include the consuming
sources in `build.scan` so usage filtering sees their templates. Downstream
crates can then write `use acme_ui::slay::*;`.

## Tokens and CSS themes

List CSS inputs under `tokens` to generate references to custom properties.
Include the theme file under `assets` to deliver the values to the browser.
See [styling](styling.md).

## Bundle size budgets

Set `build.budget.js` and `build.budget.css` in [sofi.toml](../reference/sofi-toml.md).
Enable `build.minify_css` and the `minify-css` build feature to run Lightning CSS
before hashing and checking sizes. The CLI includes this feature. Compression
for HTTP delivery is separate from the size check.
