# shoelace

An axum and maud server that renders an account settings screen from eleven Shoelace components (`sl-tab-group`, `sl-card`, `sl-input`, `sl-select`, `sl-switch`, `sl-button`, `sl-badge`, `sl-dialog` and their parts) with the types sofi generates from the package's `custom-elements.json`. The library comes from the npm registry. The page loads it in the browser from `static/vendor`, which `sofi vendor` fills, through the import map sofi generates.

```sh
cargo install sofi-cli      # or: cargo run -p sofi-cli -- from the repository root
sofi fetch
sofi gen                    # writes src/ui.rs, which is not committed
sofi vendor static/vendor
cargo run                   # http://127.0.0.1:3000, PORT changes the port
```

`sofi.toml` pins `@shoelace-style/shoelace` and its dependencies. A registry package has no `build.rs`: `sofi gen` writes `src/ui.rs` from the cache, and `src/main.rs` declares it with `mod ui`. `only` keeps the eleven tags the page uses, so the generated file is about 6500 lines instead of 25000 (874 KB, every element). Without `only`, `sofi gen` takes about 0.6 s; `sofi vendor` takes more than a minute either way, because it copies the whole package (1092 files, 11 MB).

What the page needs from Shoelace itself, as its docs say:

- the theme: `<link rel="stylesheet" href="/vendor/@shoelace-style/shoelace@2.20.1/dist/themes/light.css">`, a file `sofi vendor` copies;
- tabs are `sl-tab` elements passed as an array to the `nav` slot setter of the tab group, which writes `slot="nav"` on each;
- icons: `assets = ["dist/assets"]` in `sofi.toml` makes `sofi vendor` copy `dist/assets` too, at the same place under the package, so `setBasePath("/vendor/@shoelace-style/shoelace@2.20.1/dist")` lets `sl-icon name="..."` load `assets/icons/<name>.svg`. The page uses only the built-in icons of the dialog and the select.
