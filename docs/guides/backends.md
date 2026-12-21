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

Enable `maud` in `build.rs` to generate the schema and `maud-macro` in the app to check templates. Keep the `maud` crate under its own name.

```toml
[dependencies]
maud = "0.27"
sofi = { version = "0.6", default-features = false, features = ["maud-macro"] }

[build-dependencies]
sofi = { version = "0.6", default-features = false, features = ["maud"] }
```

Both `experimental-components` and `experimental-htmx` include `maud-macro`. For unreleased features, use the same Sofi checkout for both dependencies, as in the [Lit and htmx example](../../examples/lit-htmx/Cargo.toml).

For a single manifest, call `sofi::maud::build` in `build.rs`, then bind the module that includes the generated file:

```rust
mod kit {
    include!(concat!(env!("OUT_DIR"), "/elements.rs"));
    sofi::bind_maud!(crate::kit);
}
```

For a [Cargo bundle](cargo-bundle.md), bind a generated library rather than the shared bundle itself. For instance, the starter binds `crate::ui::lib_starter_kit` inside `mod ui`. Each wrapper selects one kit and is visible within the crate. Without a wrapper, use `sofi::maud_html!(crate::ui::lib_starter_kit; starter-notice { "Ready" })`.

Import `kit::html` instead of `maud::html` to check templates at compile time. Plain `maud::html!` skips schema checks. To mix kits, embed `(other::html! { ... })`.

Use the generated tag name and the manifest's attribute names:

- `(expr)` passes a typed value, including a generated enum variant.
- A bare flag sets `true`. `disabled=[condition]` calls a boolean setter.
- `tabindex=(3)`, `title=[maybe_title]` and `inert[enabled]` use typed global setters.
- `.base.active[enabled]` combines static and conditional classes.

Sofi rejects unknown attributes and misspelled tags within edit distance 2 of a kit tag. Other unknown hyphenated tags require [local components](#local-components-experimental).

Without a setter, `aria-*`, `data-*`, `hx-*` and lowercase `on…` handlers pass through as HTML attributes. HTML escaping does not validate URLs, JavaScript or CSS.

### Local components (experimental)

> [!WARNING]
> Local components and `#[component]` are experimental and may change. Under `[dependencies]`, use `sofi = { version = "0.6", default-features = false, features = ["experimental-components"] }`. Without this feature, an unknown hyphenated tag is an `unknown custom element` error.

A hyphenated tag that is not in the kit lowers to your own `maud::Render` builder, resolved by normal Rust name resolution in the caller's scope (`use crate::views::kit;`). No config file is needed. The first segment is the module, the rest is the PascalCase type: `kit-danger-button` is `kit::DangerButton`, `kit-notice` is `kit::Notice`.

| Template | Lowered to |
| --- | --- |
| `kit-notice ...` | `(maud::Render::render(&kit::Notice::new() ... ))`, spliced |
| `title="x"`, `size=(expr)` | `.title("x")`, `.size(expr)` |
| `data-*`, `aria-*`, `hx-*`, `style`, `role`, `slot`, `on…` | pass-through: `.attr("hx-post", v)`, `.attr_optional(name, opt)` for `=[opt]`, `.attr_flag(name, on)` for a bare name or `name[on]` |
| any other name, e.g. `full-width=...` | `.full_width(...)` (kebab-case becomes snake_case) |
| `name=[expr]` | `.name_opt(expr)` (passes an `Option<T>` directly) |
| bare `solid`, `full-width` | `.solid()`, `.full_width()` (no arguments) |
| `solid?[cond]`, `solid[cond]` | `.solid_if(cond)` (conditional runtime `bool`) |
| `.foo`, `.foo[cond]` | `.class("foo")`, `.class_if("foo", cond)` |
| `#id` | `.id("id")`; a second `#id` is an error |
| `{ ... }` | `.children(maud::html! { ... })`; nested local and kit tags are lowered too |
| `{}` or `;` | no `.children` call |

A tag that is a near miss of a kit tag (for example `ui-buton`) is still an `unknown custom element` error with a `did you mean` hint. Kit-only checks, such as the default-slot check, do not apply to local components.

#### `#[component]` (experimental)

`sofi::component` (feature `experimental-components`) writes that builder for you from a plain function:

```rust
use sofi::component;
use maud::{Markup, html};

#[component]
pub fn notice(icon: &str, #[prop(default = 20)] size: u8, solid: bool, class: Option<&str>, children: Markup) -> Markup {
    html! { div class=[class] data-solid[solid] { (icon) (size) (children) } }
}
// sofi::maud_html!(ui; kit-notice icon="lock" size=(16) solid .wide { "Saved" })
```

The function becomes a private inner `fn` (still unit-testable). The macro generates, with the function's visibility:

- A struct named after the function in PascalCase (`notice_box` -> `NoticeBox`) and `Notice::new()`. All reference props (`&str`, `&[T]`, `Option<&str>`) share one generated lifetime `'a`. Generic functions are rejected.
- One setter per argument, named like the argument and taking its type as written. For `Option<T>`, `.prop(val)` takes `T` (`prop=(val)`) and `.prop_opt(opt)` takes `Option<T>` (`prop=[opt]`). A `bool` prop has both a zero-argument flag setter (`.solid()`) and a conditional setter (`.solid_if(cond)` for `solid?[cond]` or `solid[cond]`). `children: Markup` gets `.children(impl maud::Render)`, which stores the rendered markup.
- `class: Option<&str>` (or `Option<String>` on a `#[derive(Props)]` struct) makes `.class("a")` append (calls are joined by a space), with `.class_if("a", cond)` and `.class_opt(opt)`. `id: Option<&str>` is an ordinary optional prop, so `.id("x")` replaces. Without those arguments there is no `.class()` or `.id()`, and the tag fails to compile.
- `impl maud::Render`, which calls the inner function with clones of the stored props, so props must be `Clone`.

For larger components, group props into a `#[derive(sofi::Props)]` struct and pass it to `#[component(props)]` (or mark the parameter `#[props]`) instead of listing many positional arguments:

```rust
use maud::{Markup, html};
use sofi::{Props, component};

#[derive(Props)]
pub struct LinkButtonProps<'a> {
    pub href: &'a str,
    pub label: Option<&'a str>,
    pub external: bool,
}

#[component(props)]
pub fn link_button(props: LinkButtonProps<'_>) -> Markup {
    html! {
        a href=(props.href) target=[props.external.then_some("_blank")] {
            @if let Some(label) = props.label { (label) }
        }
    }
}
```

Required props are checked when you build. A prop is **required** unless its type is `Option<_>` or `bool`, it is `children`, or it carries `#[prop(default)]` (uses `Default::default()`) or `#[prop(default = expr)]`. Other `#[prop(..)]` keys are an error. The struct has one marker parameter per required prop, and `Render` is implemented only once each is set, so a missing prop is the error ``kit-notice` is missing required prop `icon```. Setting a required prop twice is allowed (the last wins). A component with no required props is a plain struct. An unknown attribute, such as a typo, is rejected with rustc's "similar name" hint.

A prop with `#[prop(into)]` takes `impl Into<T>`, so a `String` prop accepts `&str`, `String` and `Cow`. It combines with `#[prop(default ..)]` and `Option<_>` props.

Raw attributes (`hx-post`, `data-*`, `aria-*`, ...) need somewhere to go. Declare `attrs: sofi::components::Attrs` and wrap the root element: `attrs.apply(html! { button { .. } })`. Maud cannot splice attribute names, so `apply` writes the escaped attributes into the first start tag of the rendered markup. A component without `attrs` rejects a raw attribute with ``kit-x` does not forward attributes; declare `attrs: Attrs``. `class_if` exists whenever the component declares `class: Option<&str>`.

`#[component]` rejects a return type other than `maud::Markup`, a `self` receiver, pattern arguments, `async`, `const` and generics, each with a spanned error.

### Typed `hx-*` attributes (experimental)

> [!WARNING]
> Typed `hx-*` attributes are experimental and may change. Under `[dependencies]`, use `sofi = { version = "0.6", default-features = false, features = ["experimental-htmx"] }`. Without this feature, `hx-*` stays raw pass-through.

With `experimental-htmx`, `maud_html!` checks `hx-*` attributes on native HTML tags, kit tags and the pass-through attributes of [local components](#local-components-experimental):

- An unknown name is an error on the attribute with a hint, for example `hx-targt` gives ``unknown htmx attribute `hx-targt`; did you mean `hx-target`?``. `hx-on…` handlers are not checked.
- `hx-swap` requires a value. Sofi checks string literals (including parenthesized literals) at compile time. Use `innerHTML`, `outerHTML`, `textContent`, `beforebegin`, `afterbegin`, `beforeend`, `afterend`, `delete` or `none`, optionally followed by modifiers. Modifiers alone are also valid. `swap:`, `settle:`, `show:`, `scroll:`, `transition:`, `ignoreTitle:` and `focus-scroll:` require a nonempty value; Sofi does not interpret payloads such as selectors or durations.
- `hx-swap=(expr)` takes a `sofi::HxSwap`, and `hx-swap=[expr]` takes an `Option<sofi::HxSwap>`. Parse runtime strings before rendering so the caller can handle `sofi::InvalidHxSwap`. Raw `String` and `&str` expressions do not compile.

```rust
use sofi::{HxSwap, InvalidHxSwap, maud_html};

fn button(input: &str, enabled: bool) -> Result<maud::Markup, InvalidHxSwap> {
    let swap: HxSwap = input.parse()?;
    Ok(maud_html!(ui; ui-button hx-swap=[enabled.then_some(swap)];))
}
```

`HxSwap::try_from` accepts either a `String` or a `&str`. Match `InvalidHxSwap` variants to distinguish errors such as an unknown style from a missing modifier value. For a reusable literal, `const TEXT: sofi::HxSwap = sofi::hx_swap!("textContent show:none");` checks the value at compile time without allocating.

To catch project-specific `data-*` typos, list the full names in `sofi.toml` when using [Cargo bundling](cargo-bundle.md):

```toml
[build]
data-attributes = ["data-confirm", "data-id"]
```

With `experimental-htmx`, this accepts `x-card data-id=[Some("a")]` and suggests `data-id` for `data-di`. The same list applies to native HTML and local components. Omit the list to allow any name, or use `[]` to reject all `data-*` names. Without the feature the macro ignores the list. Plain `maud::html!` does not use Sofi’s schema.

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
sofi = { package = "sofi-cli", version = "0.6" }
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
sofi = { version = "0.6", default-features = false, features = ["maud"] }
```

```rust
// build.rs
fn main() -> Result<(), sofi::Errors> {
    sofi::maud::build("../ui-kit/custom-elements.json")
}
```

## Unused and deprecated bindings

Generated items emit `#[allow(dead_code)]`, so unused elements do not warn when you use only part of a library. You can also split each element behind a Cargo feature with `layout = "features"` and `sofi gen --print-features` to skip compiling unused elements. Deprecated manifest items still emit `#[deprecated]` on user-facing items.
