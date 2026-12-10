# Backends and build.rs

## Choose a backend

| Backend | Crate dependencies | Generated API |
| --- | --- | --- |
| `html` (default) | None | `Display` element builders, `import_map()`, `script_tags(&[Tag::...])` |
| `maud` | `maud` | `maud::Render` builders, `import_map_markup()`, `script_tags_markup(&[Tag::...])` |
| `leptos` | `leptos`, `wasm-bindgen`, `js-sys`, `web-sys` | `components` module for `view!`, `Signal` props, `on_<event>`, `on_ref` |
| `dioxus` | `dioxus`, `wasm-bindgen`, `js-sys`, `web-sys` | `components` module for `rsx!`, `Reflect::set` props, `on_<event>`, `on_ref` |

See [tests/compile/Cargo.toml](../../tests/compile/Cargo.toml) and [tests/compile/src/lib.rs](../../tests/compile/src/lib.rs) for working Leptos and Dioxus dependency features and component calls.

### Migrating generated client properties from 0.1.0

After regenerating Leptos or Dioxus bindings, check properties whose TypeScript type *contains* a callback. For `Array<() => void>`, pass the JavaScript array as a `wasm_bindgen::JsValue` (in a local `Signal` for Leptos), not a `js_sys::Function`. The mounted getter now returns `Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>` for that non-null array; inspect it as an array rather than calling it. A single nullable callback such as `null | (() => void)` has a `Result<Option<js_sys::Function>, wasm_bindgen::JsValue>` getter.

## SSR, hydration, and FOUC

`html` and `maud` emit HTML attributes and slotted children only. `leptos` and `dioxus` also set JS-only properties and attach `on_<event>` listeners on mount or client hydration (events fired before hydration do not run callbacks).

To hide un-upgraded tags until the browser defines them, put CSS in `<head>` or render `Tag::SlButton.fouc_css()`:

```css
sl-button:not(:defined) { visibility: hidden; }
```

## Typed Maud templates

With `maud-macro`, `ui::html! { ui-button disabled { "Save" } }` calls the manifest-generated builder without a Rust builder splice. See [setup, attribute rules, and coverage](../proposals/typed-maud-macro.md). Plain `maud::html!` remains unchecked by Sofi.

## Load a synced bundle with Maud

With a Maud output and `[vendor]` configured, run `sofi sync --used --bundle` and serve `[vendor].dir` at its configured URL prefix. Include the generated module (here `ui`) and call the helper once per full document, from just **one** binding module if several share the bundle:

```rust
maud::html! { head { (ui::bundle_head_markup()) } }
```

Each call emits one external `type="module"` script with the published, content-hashed URL. No import map, tag list or render-time collection is required. `--used` scans fragment sources too: an htmx response can render its component without adding anything to the initial page body or the fragment's head. Re-sync and rebuild when the selection or JavaScript changes.

The helper is generated only for Maud when the generator receives a bundle URL. Plain `sofi gen`, unbundled sync, and `loader = "bundle"` **alone** do not provide one. Existing tag-based and import-map helpers are unchanged; use those instead for unbundled modules.

## Regenerate from build.rs

### Option 1: Shared `sofi.toml`

Add `sofi-cli` under `[build-dependencies]` as `sofi` in `Cargo.toml`, call `sofi::build()?` in `build.rs`, and include the file from `OUT_DIR` (ensure `sofi fetch` has populated the cache for registry pins):

```toml
[build-dependencies]
sofi = { package = "sofi-cli", version = "0.1" }
```

```rust
// build.rs
fn main() -> Result<(), Box<dyn std::error::Error>> {
    sofi::build()?;
    Ok(())
}
```

```rust
// src/lib.rs
mod ui {
    include!(concat!(env!("OUT_DIR"), "/src/ui.rs"));
}
```

### Option 2: Direct manifest codegen

For Cargo-managed packages and assets, see [Bundle used components with Cargo](cargo-bundle.md). For direct generation from just a local manifest, depend on `sofi` directly and include `elements.rs`:

```toml
[build-dependencies]
sofi = { version = "0.1", features = ["maud"] }
```

```rust
// build.rs
fn main() -> Result<(), sofi::Errors> {
    sofi::maud::build("../ui-kit/custom-elements.json")
}
```

## Unused and deprecated bindings

Generated items emit `#[allow(dead_code)]`, so unused elements do not warn when you use only part of a library. You can also split each element behind a Cargo feature with `layout = "features"` and `sofi gen --print-features` to skip compiling unused elements. Deprecated manifest items still emit `#[deprecated]` on user-facing items.
