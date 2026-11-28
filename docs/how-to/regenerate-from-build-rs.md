# Regenerate from build.rs

Goal: use one `sofi.toml` to generate the same Rust module with `sofi gen` or a Cargo build script.

covers: `sofi::build`, `sofi gen`, `OUT_DIR`, `sofi init --build-rs`

## Configure the library

Use Rust 1.100 or later. From the directory containing your package's `Cargo.toml`, add the local library whose `package.json` declares its custom elements manifest.

```sh
sofi add ../ui-kit --backend maud --output src/ui.rs
```

For a registry library, give `sofi add` the package name and version range instead. For example, this command configures Shoelace with the same backend and output path.

```sh
sofi add '@shoelace-style/shoelace@^2' --registry https://registry.npmjs.org/ --backend maud --output src/ui.rs
```

Commit `sofi.toml` with its pins and any registry routing in `.npmrc`. On a fresh checkout, run `sofi fetch` to populate the cache. Both generation paths read local library folders and the pinned packages in the cache without requiring `node_modules`.

## Generate during the Cargo build

Add Maud to your application's dependencies and give the `sofi-cli` build dependency the name `sofi` in `Cargo.toml`.

```toml
[dependencies]
maud = "0.27"

[build-dependencies]
sofi = { package = "sofi-cli", version = "0.1" }
```

Create `build.rs` beside `Cargo.toml`.

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    sofi::build()?;
    Ok(())
}
```

With this configuration, `sofi gen` writes `src/ui.rs` relative to `sofi.toml`. The build script resolves the same output path under Cargo's `OUT_DIR`. Include that file in your crate.

```rust
mod ui {
    include!(concat!(env!("OUT_DIR"), "/src/ui.rs"));
}
```

Run `cargo build` to generate and compile the module. Cargo reruns the script when the configuration, manifest or local type inputs change.

You can also keep the configuration under `[package.metadata.sofi]` in `Cargo.toml`. To move it to `sofi.toml`, remove the metadata table in the same edit. Cargo watches `Cargo.toml`, so the next build discovers the new configuration. If you add `sofi.toml` and leave the metadata in place, the build script reports the conflict the next time a watched input changes. To catch this conflict even when Cargo reports the package as fresh, run `sofi pins` in CI before `cargo build`. It checks the configuration without fetching packages or writing files.

## Generate directly from a local manifest

For a local library, `sofi init ../ui-kit --backend maud --build-rs` writes a build script that calls `sofi::maud::build`. If a script already exists, the command prints the lines to add. Follow its printed build-dependency and include instructions for `$OUT_DIR/elements.rs`. The resulting entry has no `output`, so `sofi gen` skips it. For registry packages, use the shared configuration above because `--build-rs` accepts only local library folders.
