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

For a local manifest without `sofi.toml` outputs (or via `sofi init ../ui-kit --backend maud --build-rs`), depend on `sofi` directly and include `elements.rs`:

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
