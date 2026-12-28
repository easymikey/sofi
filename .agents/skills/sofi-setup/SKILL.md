---
name: sofi-setup
description: "Set up Sofi in Cargo.toml and sofi.lock, configure npm registry auth without .npmrc, wire Cargo OUT_DIR bundles, scripts_markup, and assets_router, or share UI across workspace crates. For typed templates use sofi-maud."
---

Work in the consuming app. Inspect `Cargo.toml`, `sofi.lock`, `build.rs`, and `sofi.toml` first. Keep one configuration source (`[package.metadata.sofi]` in `Cargo.toml` + `sofi.lock`, or standalone `sofi.toml`) and one output owner. For the step-by-step drop-in guide, see [Axum + Maud + HTMX drop-in playbook](docs/guides/axum-maud-htmx.md).

## 1. Resolve Cargo dependencies and config

- Match the `sofi` version across `[dependencies]` and `[build-dependencies]` (e.g. `0.7`), or use workspace paths for local checkouts.
- Prefer `[package.metadata.sofi]` in `Cargo.toml` paired with `sofi.lock` for `[pins]` (inline `[package.metadata.sofi.pins]` must not coexist with `sofi.lock`). CLI commands reject having both `sofi.toml` and `[package.metadata.sofi]`; pass `--config Cargo.toml` when using `Cargo.toml`.

```toml
[dependencies]
sofi = { version = "0.7", features = ["htmx"] }
axum = "0.8"
maud = { version = "0.27", features = ["axum"] }

[build-dependencies]
# Recommended CLI-backed build (`sofi::cli_build`):
sofi = { version = "0.7", default-features = false }
# Or embedded generator (`sofi::build`): features = ["axum", "maud"]
```

## 2. Configure npm packages and registry auth

- Add component libraries, token CSS packages, and browser scripts under `[package.metadata.sofi.dependencies]`:

```toml
[package.metadata.sofi]
registry = "https://registry.npmjs.org/"

[package.metadata.sofi.registries.internal]
url = "https://npm.example.com/repository/npm-private/"
scopes = ["@internal"]

[package.metadata.sofi.dependencies]
"@shoelace-style/shoelace" = "2.20.1"
"htmx.org" = "2.0.11"
```

- **Automatic `PackageJson` inference:** for packages without `customElements`, explicit `assets`, `bundle`, or codegen keys, `build.rs` automatically picks CSS from `style`, `exports["."]` (`style` or `.css` `default`), or a `.css` `main`, plus minified browser files from `unpkg` and `jsdelivr` (`"htmx.org"` and token-only CSS packages need no `assets = [...]`).
- Use `sofi add '@shoelace-style/shoelace@^2' --config Cargo.toml` or `sofi add ../ui --config Cargo.toml` (for a folder whose `package.json` declares `customElements`) to resolve and update `sofi.lock`.
- **Auth without `.npmrc`:** set `SOFI_REGISTRY_TOKEN` (Bearer) or `SOFI_REGISTRY_AUTH` (Basic `user:password` or Base64) for the default `registry`, and `SOFI_REGISTRIES_<NAME>_TOKEN` / `SOFI_REGISTRIES_<NAME>_AUTH` for named `[package.metadata.sofi.registries.<name>]` (`<NAME>` uppercased ASCII, non-alphanumerics like `-` replaced with `_`). Credentials bind strictly to that registry's host, port, and path prefix. Existing `.npmrc` files remain supported as a fallback.
- **Automatic pin fetching:** `cargo build` and `cargo run` fetch missing pinned tarballs automatically via `sofi fetch` when `sofi-cli` is installed. Run `sofi fetch` explicitly before `--offline`, `CARGO_NET_OFFLINE=true`, or `SOFI_OFFLINE=1` CI builds.

## 3. Wire Cargo `OUT_DIR` or checked-in sync

- **Cargo-owned `OUT_DIR` (recommended):** keep `default-features = false` in `[build-dependencies]` and call `sofi::cli_build::sync_out_dir_axum(std::path::Path::new("."))` (or `sync_out_dir` without Axum). Set `SOFI_BIN` if the matching `sofi` binary is not first on `PATH`.
- **Embedded `build.rs` (no CLI binary):** enable `features = ["axum", "maud"]` (or `["build", "maud"]` without Axum) and call `sofi::build::sync_used_bundle_axum()` (or `sync_used_bundle()`). When `maud` is enabled on `sofi`, `[package.metadata.sofi.build].backend` defaults to `"maud"` automatically.
- **Checked-in outputs:** only when the project commits generated Rust files and `[vendor].dir`, run `sofi sync` (preserving `--used`, `--bundle`, `--offline`) and verify with `sofi sync --check`.

## 4. Deliver assets and share across workspace crates

- In the UI-owning crate root, expand `sofi::ui!(htmx);` (or `sofi::ui!();` without strict `hx-*` checks). Emit `(ui::bundle_head_markup())` and `(ui::scripts_markup())` once inside `<head>`, and mount `.merge(ui::assets_router())` on `axum::Router`.
- **Multi-crate workspace UI crate:** put `[package.metadata.sofi]`, `sofi.lock`, and `build.rs` in the shared UI crate (e.g. `acme_ui`), expose `sofi::ui!(pub htmx);` at its root, and set `[package.metadata.sofi.vendor] scan = ["src", "../app/src"]` so templates in sibling crates are traced into the JS bundle. Consuming crates import `use acme_ui::ui::prelude::*;` and mount `acme_ui::ui::assets_router()`.

## Verify

Run `cargo check` and integration tests for the app, confirming HTTP 200 for `/`, `ui::bundle_head_markup()` stylesheets and bundle, `ui::scripts_markup()` scripts, and custom element upgrades in the browser. Report any unverified registry or browser step.
