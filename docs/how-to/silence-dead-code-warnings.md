# Silence dead-code warnings

Goal: build a crate that uses only some elements of a library without `dead_code` warnings.

covers: generated modules, the `features` layout

## Before you start

The generated code carries no `#[allow]` or `#[expect]`, so every element, enum and helper your crate does not use warns. Elements the manifest deprecates make the generated code use deprecated items, which warns as `deprecated`.

## Steps

Pick one of these.

1. Allow the lint where the module is declared:

   ```rust
   #[allow(dead_code)]
   mod ui_kit;
   ```

   For a module included from a build script, put `#![allow(dead_code)]` inside the module that holds the `include!`. Add `deprecated` to the list when the library deprecates elements.

2. Allow it for the whole crate in `Cargo.toml`:

   ```toml
   [lints.rust]
   dead_code = "allow"
   ```

3. Generate each element behind a cargo feature, and enable only the elements you use. Set `layout = "features"` on the entry in `sofi.toml`, or pass `--layout features` to `sofi gen`, and print the feature table for `Cargo.toml`:

   ```sh
   sofi gen --manifest ../ui-kit/dist/custom-elements.json --layout features -o src/ui_kit --print-features
   ```

   ```toml
   [features]
   "ui-badge" = []
   "ui-button" = []
   "ui-card" = []
   "ui-list" = []
   ```

## Check

`cargo build` prints no `dead_code` warning for the generated module.
