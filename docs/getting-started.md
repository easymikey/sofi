# Getting started

Run an Axum app with Maud and htmx. Clicking a button fetches an HTML fragment containing the `starter-notice` Web Component from the server. Requires Rust 1.96 or later.

> **Adding Sofi to an existing app?** Follow the [Axum + Maud + HTMX drop-in playbook](guides/axum-maud-htmx.md) to start in 60 seconds with zero `build.rs` or npm, then layer in Web Component bundling and production patterns.

## Set up the project

Install `sofi-cli` and scaffold a new starter app:

```sh
cargo binstall sofi-cli
# or build from source: cargo install --locked sofi-cli
sofi new demo
cd demo
```

`sofi new` creates a runnable workspace with `[package.metadata.sofi]` in `Cargo.toml`, a local `kit/` Web Component (`starter-notice`), `theme.css`, and `htmx.min.js`.

For projects with pinned npm dependencies in `sofi.lock`, `build.rs` automatically fetches missing packages during online `cargo build` or `cargo run` when `sofi-cli` is installed. Run [`sofi fetch`](guides/packages.md#registry-packages-and-offline-cache) ahead of time only for `--offline` builds.

## Render a page and fragment

In [src/main.rs](../crates/sofi-cli/starter/src/main.rs), two lines bind the generated schema in `OUT_DIR/ui.rs` and enable strict `hx-*` attribute checks:

```rust
sofi::ui!(htmx);
use ui::prelude::*;
```

`ui::bundle_head_markup()` emits stylesheet links and the bundled component script, `ui::scripts_markup()` emits deferred scripts such as `htmx.min.js`, and `ui::assets_router()` serves them directly from memory.

Run the server:

```sh
cargo run
```

`build.rs` generates the typed bindings, bundles the used JavaScript, pre-compresses `.gz` assets, and embeds everything in the binary.

## Verify in the browser

Open <http://127.0.0.1:3000/> and click **Request a notice**. **Hello from Axum!** appears below the button without reloading the page.

Next: [style the component with CSS themes](guides/styling.md) or [configure npm dependencies in `Cargo.toml` and `sofi.lock`](guides/cargo-toml.md).
