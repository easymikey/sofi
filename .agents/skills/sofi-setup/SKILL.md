---
name: sofi-setup
description: "Configure Sofi dependencies, sofi.toml, sofi.lock, registry authentication, Cargo build scripts, embedded Axum assets or shared UI crates."
---

1. Inspect the consumer's `Cargo.toml`, `sofi.toml`, `sofi.lock` and `build.rs`. For local components alone, use the Sofi runtime and Maud without a build script.
2. Keep package requirements in `sofi.toml` and exact pins in the sibling `sofi.lock`. Use `sofi init` for a new configuration, then `sofi add` or `sofi remove`. Keep dependencies in script and stylesheet load order. Write registry `scopes` as an array. Follow [package setup](../../../docs/guides/packages.md) for `SOFI_REGISTRY_TOKEN` / `SOFI_REGISTRY_AUTH`. Never write credentials to the project.
3. Match Sofi versions on the runtime and build dependencies. Follow [Cargo bundling](../../../docs/guides/cargo-bundle.md) for CLI versus embedded generation. For Maud 0.28 use `maud-0-28` without defaults on both dependencies. Standalone `sofi build` detects projects that use only Maud 0.28. Use `sofi::build::sync()` or `sync_axum()` from `build.rs`.
4. Bind `OUT_DIR/ui.rs` with `sofi::slay!();` and `use slay::*;` at the crate root. For a shared library, use `sofi::slay!(pub);` and `use acme_ui::slay::*;` downstream. Include consuming template directories in `build.scan`. Strict HTMX checks activate with `htmx` or `maud-0-28`. Insert `slay::head()` and deferred `slay::scripts()` once. With Axum, merge `slay::router()`.
5. Run `sofi fetch` for registry packages and `cargo check --locked --offline` in a prepared consumer. Check the resulting asset URLs against `build.url-prefix` and the router mount.
