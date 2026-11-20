# Regenerate from build.rs

Goal: let cargo regenerate the code on every build instead of committing it.

covers: `sofi init --build-rs`, `sofi::maud::build`, `OUT_DIR`

## Before you start

The library is in `sofi.toml` and its packages are in the cache (`sofi fetch` on a fresh checkout). The examples use the maud backend; the other backends have the same `build` function under `sofi::html`, `sofi::dioxus` and `sofi::leptos`.

## Steps

1. Run `sofi init` with `--build-rs`:

   ```sh
   sofi init ../ui-kit --backend maud --build-rs
   ```

   The `sofi.toml` entry has no `output`, so `sofi gen` skips it. When the project has no `build.rs`, sofi writes one; otherwise it prints the lines to add. For a registry library, the path points at the pinned version in the cache.

   ```rust
   fn main() -> Result<(), sofi::Errors> {
       sofi::maud::build("../ui-kit/dist/custom-elements.json")
   }
   ```

2. Add `sofi` under `[build-dependencies]` in `Cargo.toml`, with only the backend you use, as `sofi init` prints it:

   ```toml
   [build-dependencies]
   sofi = { version = "0.1.0", features = ["maud"] }
   ```

3. Include the generated file, which the build script writes to `$OUT_DIR/elements.rs`:

   ```rust
   mod ui_kit {
       #![allow(dead_code)]
       include!(concat!(env!("OUT_DIR"), "/elements.rs"));
   }
   ```

## Check

`cargo build` succeeds. The build script prints `cargo::rerun-if-changed` for the manifest and the `package.json` and `.d.ts` files it read, so cargo reruns it when the library changes. It also watches the cache directory of a pinned package the cache lacks and the file a specifier that led nowhere would lead to, so it reruns after `sofi fetch` and when a missing `.d.ts` appears.
