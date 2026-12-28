# Backends and build.rs

## Choose a backend

| Backend | Crate dependencies | Generated API |
| --- | --- | --- |
| `html` (default) | None | `Display` element builders, `import_map()`, `script_tags(&[Tag::...])` |
| `maud` | `maud` | `maud::Render` builders, `import_map_markup()`, `script_tags_markup(&[Tag::...])` |
| `leptos` | `leptos`, `wasm-bindgen`, `js-sys`, `web-sys` | `components` module for `view!`, `Signal` props, `on_<event>`, `on_ref` |
| `dioxus` | `dioxus`, `wasm-bindgen`, `js-sys`, `web-sys` | `components` module for `rsx!`, `Reflect::set` props, `on_<event>`, `on_ref` |

See [tests/compile/Cargo.toml](../../tests/compile/Cargo.toml) and [tests/compile/src/lib.rs](../../tests/compile/src/lib.rs) for working Leptos and Dioxus dependency features and component calls, and [examples/shoelace/src/main.rs](../../examples/shoelace/src/main.rs) for a standalone Maud example.

### Migrating generated client properties from 0.1.0

After regenerating Leptos or Dioxus bindings, check properties whose TypeScript type *contains* a callback. For `Array<() => void>`, pass the JavaScript array as a `wasm_bindgen::JsValue` (in a local `Signal` for Leptos), not a `js_sys::Function`. The mounted getter now returns `Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>` for that non-null array; inspect it as an array rather than calling it. A single nullable callback such as `null | (() => void)` has a `Result<Option<js_sys::Function>, wasm_bindgen::JsValue>` getter.

## SSR, hydration, and FOUC

`html` and `maud` emit HTML attributes and slotted children only. `leptos` and `dioxus` also set JS-only properties and attach `on_<event>` listeners on mount or client hydration (events fired before hydration do not run callbacks).

To hide un-upgraded tags until the browser defines them, put CSS in `<head>` or render `Tag::SlButton.fouc_css()`:

```css
sl-button:not(:defined) { visibility: hidden; }
```

## One `html!` macro

For native HTML and local Rust components, you only need `maud = "0.27"` and `sofi` with its default features (`maud-macro`). No manifest, CLI, or `build.rs` is required:

```rust
use sofi::prelude::*;

mod kit {
    use sofi::prelude::*;

    #[component]
    pub fn label(text: &str) -> Markup {
        html! { span { (text) } }
    }
}

fn page() -> Markup {
    html! { main { kit-label text="Ready"; } }
}
```

When you add Web Components, [bind a schema](#typed-maud-templates) and replace the template module's import with `use crate::ui::prelude::*;`. Call sites using `html!` stay unchanged. Do not import both preludes or `maud::html` into the same scope. Qualified `sofi::html!` never uses a schema, and `maud::html!` bypasses Sofi checks.

## Typed Maud templates

Enable `maud` in `build.rs` to generate the schema and `maud-macro` in the app to check templates. Keep the `maud` crate under its own name.

```toml
[dependencies]
maud = "0.27"
sofi = { version = "0.7", features = ["htmx"] }

[build-dependencies]
sofi = { version = "0.7", default-features = false, features = ["maud"] }
```

For unreleased workspace features, point both dependencies at the same local checkout as in [examples/lit-htmx/Cargo.toml](../../examples/lit-htmx/Cargo.toml).

For a single local manifest, call `sofi::maud::build` in `build.rs`:

```rust
fn main() -> Result<(), sofi::Errors> {
    sofi::maud::build("../ui-kit/custom-elements.json")
}
```

Then include and bind the generated module in your application:

```rust
mod ui {
    sofi::include_ui!(crate::ui, "/elements.rs");
}

use crate::ui::prelude::*;
```

`include_ui!` combines `include!` and `sofi::bind_maud!`. `ui::prelude::*` exports the schema-checked `html!`, kit builders, `Markup`, `Props`, and `component`. Plain `maud::html!` skips schema checks. To render a second kit inside a template, splice `(other::html! { ... })`.

When you use [Cargo bundling](cargo-bundle.md) instead of `sofi::maud::build`, Sofi emits `OUT_DIR/ui.rs`. For a single Maud schema, two lines at the crate root bind everything:

```rust
sofi::ui!();
use ui::prelude::*;
```

For [strict HTMX checks](#strict-htmx-attribute-checking), replace the first line with `sofi::ui!(htmx);`, as in the [starter app](../../crates/sofi-cli/starter/src/main.rs). In a shared workspace UI crate, use `sofi::ui!(pub htmx);` so downstream crates can import `use acme_ui::ui::prelude::*;`. When multiple libraries exist in `ui.rs`, pick one inside `mod ui` via `sofi::include_ui!(crate::ui::lib_starter_kit, htmx);`, or call `sofi::maud_html!(htmx; crate::ui::lib_starter_kit; starter-notice { "Ready" })`.

Use the generated tag name and the manifest's attribute names:

- `(expr)` passes a typed value, including a generated enum variant.
- A bare flag sets `true`, and `disabled=[condition]` calls a boolean setter.
- `tabindex=(3)`, `title=[maybe_title]`, and `inert[enabled]` use typed global setters.
- `.base.active[enabled]` always adds `base` and adds `active` when `enabled` is true.

Sofi rejects unknown attributes and misspelled tags within edit distance 2 of a kit tag. Other hyphenated tags resolve to [local components](#local-components).

Without a dedicated setter, `aria-*`, `data-*`, `hx-*`, and lowercase `on…` handlers pass through as HTML attributes. HTML escaping does not validate URLs, JavaScript, or CSS.

### rust-analyzer completions

Build the crate once (`cargo build`) so Sofi generates the schema under `OUT_DIR`. No editor plugin or snippet setup is required. Inside `html!`, type prefixes and trigger completion:

- For native HTML: `div cl` completes to `div class`.
- For Rust keywords: `button r#type="submit"` emits HTML `type="submit"`.
- For Web Components (such as `sl-button` with `variant`): complete one hyphen-separated segment at a time (`sl-but` -> `sl-button`, then `sl-button va` -> `sl-button variant`).

rust-analyzer completes hyphenated tags one segment at a time and does not suggest unknown full tags from an empty cursor.

## Local components

`maud-macro` (included in `default`) provides local Rust components, `#[component]`, and `#[derive(Props)]`.

Without a bound manifest, use the `kit-` prefix (alias another module with `use crate::widgets as kit;`). With a bound schema, Sofi resolves three local component tag families in caller scope when the tag is absent from the manifest:

| Tag family | Resolved Rust module and type | Example |
| --- | --- | --- |
| `kit-*` | `kit::<PascalCase>` | `kit-danger-button` -> `kit::DangerButton` |
| `*-kit-*` | `<prefix>_kit::<PascalCase>` | `acme-kit-document-table` -> `acme_kit::DocumentTable` |
| `*-ui-*` | `<prefix>_ui::<PascalCase>` | `acme-ui-setting-row` -> `acme_ui::SettingRow` |

No config file is needed; just bring the module into scope (`use crate::views::kit;` or `mod acme_kit;`).

| Template | Lowered to |
| --- | --- |
| `kit-notice ...` | `(maud::Render::render(&kit::Notice::new() ... ))`, spliced |
| `title="x"`, `size=(expr)` | `.title("x")`, `.size(expr)` |
| `data-*`, `aria-*`, `hx-*`, `style`, `role`, `slot`, `on…` | pass-through: `.attr("hx-post", v)`, `.attr_optional(name, opt)` for `=[opt]`, `.attr_flag(name, on)` for a bare flag or `name[on]` |
| any other name, e.g. `full-width=...` | `.full_width(...)` (kebab-case becomes snake_case) |
| `name=[expr]` | `.name_opt(expr)` (passes an `Option<T>` directly) |
| bare `solid`, `full-width` | `.solid()`, `.full_width()` (no arguments) |
| `solid?[cond]`, `solid[cond]` | `.solid_if(cond)` (conditional runtime `bool`) |
| `.foo`, `.foo[cond]` | `.class("foo")`, `.class_if("foo", cond)` |
| `#id` | `.id("id")`; a second `#id` is an error |
| `{ ... }` | `.children(maud::html! { ... })`; nested local and kit tags are lowered too |
| `{}` or `;` | no `.children` call |

A near miss of a kit tag (such as `sl-buton` when `sl-button` is in the kit) remains an `unknown custom element` error with a `did you mean` hint. Manifest-only checks, such as default-slot checks, do not apply to local components.

### `#[component]` and `#[derive(Props)]`

`sofi::component` builds a typed `maud::Render` builder from a plain function:

```rust
use sofi::prelude::*;

#[component]
pub fn notice(
    icon: &str,
    #[prop(default = 20)] size: u8,
    solid: bool,
    class: Option<&str>,
    children: Markup,
) -> Markup {
    html! { div class=[class] data-solid[solid] { (icon) (size) (children) } }
}
```

The function becomes a private inner `fn` (still callable from unit tests). With the function's visibility, the macro generates `Notice`, `Notice::new()`, and setters for each argument:

- Reference parameters (`&str`, `&[T]`, `Option<&str>`) and borrowed `Cow<'_, str>` fields share a generated lifetime `'a` on the builder struct.
- For `Option<T>`, `.prop(val)` takes `T` (`prop=(val)`) and `.prop_opt(opt)` takes `Option<T>` (`prop=[opt]`). A `bool` prop gets `.solid()` and `.solid_if(cond)` (`solid?[cond]` or `solid[cond]`). `children: Markup` gets `.children(impl maud::Render)`.
- `class: Option<&str>` (or `Option<String>` on `#[derive(Props)]`) makes `.class("a")` append space-separated classes and generates `.class_if("a", cond)` and `.class_opt(opt)`. `id: Option<&str>` is an ordinary optional prop where `.id("x")` replaces the value. Without those fields, `.class()` and `.id()` fail to compile.
- `impl maud::Render` clones stored values when calling the inner function, so all props must implement `Clone`.

For larger components, group fields into a `#[derive(Props)]` struct. `#[component]` recognizes a single `props: NameProps<'_>` parameter automatically (`#[component(props)]` and `#[props]` also work):

```rust
use std::borrow::Cow;
use sofi::prelude::*;

#[derive(Props)]
pub struct SearchProps<'a> {
    pub query: Cow<'a, str>,
    pub disabled: bool,
}

#[component]
pub fn search(props: SearchProps<'_>) -> Markup {
    html! { input type="search" value=(props.query) disabled=[props.disabled]; }
}
```

Call it from a template as `kit-search query=(Cow::Borrowed("Invoices"));`.

Every prop is **required** at compile time unless its type is `Option<_>` or `bool`, it is named `children`, or it has `#[prop(default)]` (`Default::default()`) or `#[prop(default = expr)]`. Missing required props fail compilation (``kit-notice` is missing required prop `icon``). Setting a required prop twice keeps the last value.

Both `#[derive(Props)]` and `#[component]` accept `impl Into<T>` automatically for `String`, `Cow<'a, str>` and `Slot<'a>`, including optional values. Pass the original value directly: an explicit `.into()` can leave the target type ambiguous. Use `#[prop(into)]` to opt in for custom types.

```rust
use sofi::prelude::*;

mod kit {
    use sofi::prelude::*;

    #[derive(Props)]
    pub struct RowProps<'a> {
        pub label: Slot<'a>,
        pub hint: Option<Slot<'a>>,
        pub children: Markup,
    }

    #[component(props)]
    pub fn row(props: RowProps<'_>) -> Markup {
        html! {
            label {
                (props.label)
                @if let Some(hint) = props.hint { small { (hint) } }
                (props.children)
            }
        }
    }
}

let row = html! {
    kit-row label="Email" hint={ strong { "Required" } } {
        input type="email";
    }
};
```

On local components, `hint={ ... }` passes a Maud `Markup` value to the prop setter. Use `Markup` for markup only or `Slot<'a>` for both text and markup. Blocks support nested components and directives and use the surrounding schema and HTMX checks. The final block still supplies `children`. Use `hint=(expr)` to pass an existing value.

Forward arbitrary attributes (`hx-post`, `data-*`, `aria-*`, `style`) by declaring `attrs: sofi::components::Attrs` (or `attrs: Attrs` via `prelude::*`) and wrapping the root element with `attrs.apply(...)` or `attrs.try_apply(...)` (which merges `class` and `style` if the root element already has them). Without `attrs`, raw attributes fail to compile.

`#[component]` requires returning `sofi::Markup` (`maud::Markup`) and rejects `self` receivers, destructured arguments, `async`, `const`, and generic parameters with spanned errors.

## Strict HTMX attribute checking

Add `features = ["htmx"]` to `sofi` under `[dependencies]`. This enables `maud-macro` (it does not bundle `htmx.min.js`), and strict checking activates only where you opt in:

- `sofi::ui!(htmx);` (or `sofi::ui!(pub htmx);`) for `OUT_DIR/ui.rs`; `sofi::include_ui!(crate::ui, "/elements.rs", htmx);` or `sofi::bind_maud!(crate::ui, htmx);` for custom paths. Strict bindings also re-export `HxSwap`, `HxTriggers`, and `hx_swap!` in `ui::prelude::*`.
- `sofi::maud_html! { htmx; crate::ui; ... }` for one schema-checked template regardless of `ui::html!` mode.
- `html! { htmx; ... }` with `use sofi::prelude::*;` for native HTML and local components without a manifest.

Without opting in, strict HTMX and `data-*` checks stay disabled even if Cargo feature unification enables `htmx` elsewhere in the workspace. Schema-declared attribute types (including manifest `hx-swap` attributes) are checked in both modes.

In strict mode, `html!` validates native HTML tags, kit tags, and pass-through attributes on [local components](#local-components):

| Attribute | Checked rule | Compile-time error example |
| --- | --- | --- |
| `hx-swap` | Swap style and/or modifiers; nonempty value required. | `hx-swap="swap:soon"` |
| `hx-target` | Nonempty target; `closest`, `find`, and `global` require an operand (`next` and `previous` may stand alone). | `hx-target=("closest")` |
| `hx-trigger` | Comma-separated items, each naming an event or `every` interval; known event modifiers checked. | `hx-trigger="click delay:soon"` |
| `hx-boost` | Lowercase `true` or `false` without whitespace. | `hx-boost="yes"` |
| `hx-sync` | Target (as in `hx-target`) and optional strategy after the first `:`: `drop`, `abort`, `replace`, or `queue` with optional `first`, `last`, or `all`. | `hx-sync=("this:unknown")` |

Unknown `hx-*` names report a typo hint (`unknown htmx attribute \`hx-targt\`; did you mean \`hx-target\`?`). `hx-on…` event handlers are left unchecked.

**Swap modifiers.** Allowed styles are `innerHTML`, `outerHTML`, `textContent`, `beforebegin`, `afterbegin`, `beforeend`, `afterend`, `delete`, and `none`. `swap:` and `settle:` require an interval; `transition:`, `ignoreTitle:`, and `focus-scroll:` accept `true` or `false`; `scroll:` and `show:` require `top` or `bottom`, optionally with a target without spaces (`show:#card:top`, or `show:none`).

**Trigger modifiers.** `delay:` and `throttle:` require an interval; `queue:` accepts `first`, `last`, `all`, or `none`; `threshold:` requires a number in `[0, 1]`; `from:`, `target:`, and `root:` require a nonempty target. Custom events and unknown modifiers are permitted; CSS selectors and JavaScript filter expressions are not parsed. Intervals are nonnegative decimal numbers in `ms` (`100`, `50ms`), `s` (`0.5s`), or `m` (`1m`).

**Dynamic values.** For `hx-target`, `hx-trigger`, `hx-boost`, and `hx-sync`, runtime expressions `(expr)` and `[expr]` pass through unparsed; validate runtime strings explicitly with `sofi::htmx::Attribute::Trigger.validate(input)?` or `sofi::HxTriggers`:

```rust
use sofi::htmx::{Attribute, InvalidValue};

fn check_trigger(input: &str) -> Result<(), InvalidValue> {
    Attribute::Trigger.validate(input)
}
```

For `hx-swap`, `(expr)` requires `sofi::HxSwap` and `[expr]` requires `Option<sofi::HxSwap>`. Raw `String` and `&str` expressions are rejected at compile time so callers handle `sofi::InvalidHxSwap` before rendering:

```rust
use sofi::{HxSwap, InvalidHxSwap, Markup};

fn button(input: &str, enabled: bool) -> Result<Markup, InvalidHxSwap> {
    let swap: HxSwap = input.parse()?;
    Ok(sofi::html! { htmx; button hx-swap=[enabled.then_some(swap)] { "Refresh" } })
}
```

`HxSwap::try_from` accepts `String` or `&str`. For reusable literals, `const TEXT: sofi::HxSwap = sofi::hx_swap!("textContent show:none");` validates at compile time without allocating.

To restrict `data-*` attributes against typos in strict mode, list allowed names under `[package.metadata.sofi.build]` (or `[build]` in `sofi.toml`):

```toml
[package.metadata.sofi.build]
data-attributes = ["data-confirm", "data-id"]
```

In strict mode, `data-id=[Some("a")]` compiles while `data-di` suggests `data-id`. Omit the key to allow any `data-*` attribute, or set `[]` to reject all `data-*` attributes.

## Load a synced bundle with Maud

With a Maud output and `[vendor]` configured, run `sofi sync --used --bundle` and serve `[vendor].dir` at its configured URL prefix. Include the generated module and call `(ui::bundle_head_markup())` once per full document, from just **one** binding module if several share the bundle:

```rust
maud::html! { head { (ui::bundle_head_markup()) } }
```

Each call emits one external `type="module"` script with the content-hashed URL. `--used` scans fragment handlers too, so htmx responses render without loading scripts in the fragment.

## Regenerate from `build.rs`

### Option 1: Shared `sofi.toml`

Add `sofi-cli` under `[build-dependencies]` as `sofi`, call `sofi::build()?` in `build.rs`, and include the generated file from `OUT_DIR` (run `sofi fetch` ahead of offline builds):

```toml
[build-dependencies]
sofi = { package = "sofi-cli", version = "0.7" }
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

For Cargo-managed packages, caching, and embedded Axum assets, see [Bundle used components with Cargo](cargo-bundle.md). For direct generation from a single local manifest, depend on `sofi` with `features = ["maud"]` in `[build-dependencies]` and call `sofi::maud::build("../ui-kit/custom-elements.json")`.

## Unused and deprecated bindings

Generated items emit `#[allow(dead_code)]`, so unused elements do not warn when you use only part of a library. You can also split each element behind a Cargo feature with `layout = "features"` and `sofi gen --print-features` to skip compiling unused elements. Deprecated manifest items emit `#[deprecated]` on user-facing items.
