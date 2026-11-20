# webawesome

An axum and maud server that renders an account settings screen from twelve Web Awesome components (`wa-callout`, `wa-tab-group`, `wa-card`, `wa-input`, `wa-select`, `wa-switch`, `wa-button`, `wa-badge`, `wa-dialog` and their parts) with the types sofi generates from the package's `custom-elements.json`. The library comes from the npm registry. The page loads it in the browser from `static/vendor`, which `sofi vendor` fills, through the import map sofi generates.

```sh
cargo install sofi-cli      # or: cargo run -p sofi-cli -- from the repository root
sofi fetch
sofi gen                    # writes src/ui.rs, which is not committed
sofi vendor static/vendor
cargo run                   # http://127.0.0.1:3000, PORT changes the port
```

`sofi.toml` pins `@awesome.me/webawesome` and its dependencies. A registry package has no `build.rs`: `sofi gen` writes `src/ui.rs` from the cache, and `src/main.rs` declares it with `mod ui`. `only` keeps the twelve tags the page uses, so the generated file is about 7300 lines instead of 50000 (1.7 MB, every element). Without `only`, `sofi gen` takes about 1.8 s; `sofi vendor` takes about two minutes either way, because it copies the whole package and its dependencies (25 MB).

What the page needs from Web Awesome itself, as its docs say:

- the stylesheet: `<link rel="stylesheet" href="/vendor/@awesome.me/webawesome@3.15.0/dist/styles/webawesome.css">`, a file `sofi vendor` copies; it includes the default theme;
- tabs are `wa-tab` elements passed as an array to the `nav` slot setter of the tab group, which writes `slot="nav"` on each;
- the dialog opens and closes through `data-dialog="open confirm"` and `data-dialog="close"` on the buttons, set with `.data("dialog", ...)`, so the page has no script of its own;
- icons are not used. Web Awesome loads its icons from the Font Awesome CDN and the package has no icon files, so there is nothing to list under `assets`; list `dist/assets` for the code-highlighting grammars a page may need.
