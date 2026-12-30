# Maud templates and Web Components

Maud renders attributes and slots on the server. The browser upgrades custom elements when their modules load.

## One `html!` macro

For native HTML and local Rust components, you only need `maud = "0.27"` and `sofi` with its default features. No manifest, CLI, or `build.rs` is required:

```rust
use sofi::prelude::*;

mod views {
    use sofi::prelude::*;

    #[component]
    pub fn status_label(text: &str) -> Markup {
        html! { span { (text) } }
    }
}

use views::status_label;

fn page() -> Markup {
    html! { main { status-label text="Ready"; } }
}
```

When you add Web Components, [bind a schema](#typed-maud-templates) and replace
`use sofi::prelude::*;` with `use slay::*;` at the crate root. In `mod views`
above, write `use crate::slay::{Markup, component, html};`. Call sites using
`html!` stay the same. Import only one `html!` per scope: `sofi::html!` has no
schema and `maud::html!` bypasses Sofi checks.

## Typed Maud templates

Enable `maud` in `build.rs` to generate the schema and `maud-macro` in the app to check templates. Keep the `maud` crate under its own name.

```toml
[dependencies]
maud = "0.27"
sofi = { version = "0.8", features = ["htmx"] }

[build-dependencies]
sofi = { version = "0.8", default-features = false, features = ["maud"] }
```

In your application:

```rust
mod slay {
    sofi::include_ui!(crate::slay, "/elements.rs");
}

use slay::*;
```

`include_ui!` combines `include!` and `sofi::bind_maud!`. The `slay` module
exports the checked `html!` and `html_lazy!` macros, kit builders, `Markup`,
`Props` and `component`. A generated builder takes precedence over a runtime
helper of the same name. For example, if the kit defines `Slot`, write
`use sofi::prelude::Slot as TextSlot;` for the runtime type. To render a second
kit inside a template, splice `(other::html! { ... })`.

When you use [Cargo bundling](cargo-bundle.md) instead of `sofi::maud::build`, Sofi emits `OUT_DIR/ui.rs`. For a single Maud schema, two lines at the crate root bind everything:

```rust
sofi::slay!();
use slay::*;
```

With the `htmx` or `maud-0-28` feature, `sofi::slay!();` enables
[strict HTMX checks](#strict-htmx-attribute-checking) automatically, as in
[Lit + HTMX](../../examples/lit-htmx/src/main.rs). In a shared UI crate, use
`sofi::slay!(pub);` so downstream crates can write `use acme_ui::slay::*;`.
When `ui.rs` contains multiple libraries, select one inside `mod slay` with
`sofi::include_ui!(crate::slay::lib_example_ui, htmx);` or call
`sofi::maud_html!(htmx; crate::slay::lib_example_ui; my-counter { "Ready" })`.

Use the generated tag name and the manifest's attribute names:

- A string literal like `variant="danger"` checks closed and open union attributes at compile time, while `(expr)` passes a dynamic value or generated enum variant.
- On a generated Web Component, a bare flag sets `true`, and `disabled=[condition]` calls a boolean setter. On a native HTML element, use `disabled[condition]` for a `bool`.
- `tabindex=(3)`, `title=[maybe_title]`, and `inert[enabled]` use typed global setters.
- `.base.active[enabled]` always adds `base` and adds `active` when `enabled` is true.

Sofi rejects unknown attributes and misspelled tags that share a prefix and lie within edit distance 2 of a kit tag. Other hyphenated tags resolve to [local components](#local-components).

Without a dedicated setter, `aria-*`, `data-*`, `hx-*` and standard DOM event
handlers such as `onclick` pass through as HTML attributes. HTML escaping does
not validate URLs, JavaScript or CSS.

### rust-analyzer completions

Build the crate once (`cargo build`) so Sofi generates the schema under `OUT_DIR`. No editor plugin or snippet setup is required. Inside `html!`, type prefixes and trigger completion:

- For native HTML: `div cl` completes to `div class`.
- For Rust keywords: `button r#type="submit"` emits HTML `type="submit"`.
- For Web Components (such as `sl-button` with `variant`): complete one hyphen-separated segment at a time (`sl-but` -> `sl-button`, then `sl-button va` -> `sl-button variant`).

rust-analyzer completes hyphenated tags one segment at a time and does not suggest unknown full tags from an empty cursor.

## Local components

`maud-macro` (included in `default`) provides local Rust components, `#[component]`, and `#[derive(Props)]`.

Every hyphenated tag `<foo-bar>` that is not in the bound Web Component schema resolves 1-to-1 (`-` -> `_`) to a `foo_bar` component function in the current Rust scope:

- **Same file:** `#[component] fn action_button(...)` is called directly as `action-button`.
- **Across modules:** `#[component] pub fn invoice_card(...)` in `mod billing` is imported with `use billing::invoice_card;` and called as `invoice-card` (or aliased with `use crate::kit::card as kit_card;` and called as `kit-card`).

No config file or namespace prefix declaration is needed. Exact manifest tags take priority; near misses of a kit tag (such as `sl-buton` when `sl-button` is in the kit) stay an `unknown custom element` error with a `did you mean` hint.

| Template | Lowered to |
| --- | --- |
| `notice-banner ...` | An eager template consumes the builder through `__sofi_into_render` and writes the result into the surrounding buffer. |
| `title="x"`, `size=(expr)` | `.title("x")`, `.size(expr)` |
| `type="submit"`, `for="email"`, `async` | `.r#type("submit")`, `.r#for("email")`, `.r#async()` |
| `role`, `slot`, `style` | The declared prop takes precedence. Otherwise, `attrs: Attrs` receives the value. |
| `data-*`, `aria-*`, `hx-*`, DOM handlers such as `onclick` | `.attr("hx-post", v)`, `.attr_optional(name, opt)` for `=[opt]`, `.attr_flag(name, on)` for a bare flag or `name[on]` |
| any other name, e.g. `full-width=...` | `.full_width(...)` (kebab-case becomes snake_case) |
| `name=[expr]` | `.name_opt(expr)` (passes an `Option<T>` directly) |
| bare `solid`, `full-width` | `.solid()`, `.full_width()` (no arguments) |
| `solid?[cond]`, `solid[cond]` | `.solid_if(cond)` (conditional runtime `bool`) |
| `.foo`, `.foo[cond]` | `.class("foo")`, `.class_if("foo", cond)` |
| `#id` | `.id("id")`; a second `#id` is an error |
| `{ ... }` | Generated tags write the opening tag, inline body and closing tag into the same buffer. Local components receive their `children` prop. |
| `{}` or `;` | no `.children` call |

Declare Rust keywords with raw identifiers, for example `r#type: &str` and
`r#async: bool`. Use `type="submit" async` in the template. Names like `once`,
`only` and `online` are ordinary props, even on a component that forwards DOM
handlers. Manifest-only checks, such as default-slot checks, do not apply to
local components.

### `#[component]` and `#[derive(Props)]`

`sofi::component` turns a plain function into a typed component:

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

With the function's visibility, the macro generates `fn notice() -> Notice<...>`, `Notice`, `Notice::new()`, and setters for each argument:

- Reference parameters (`&str`, `&[T]`, `Option<&str>`) and borrowed `Cow<'_, str>` fields share a generated lifetime `'a` on the builder struct.
- For `Option<T>`, `.prop(val)` takes `T` (`prop=(val)`) and `.prop_opt(opt)` takes `Option<T>` (`prop=[opt]`). A `bool` prop gets `.solid()` and `.solid_if(cond)` (`solid?[cond]` or `solid[cond]`). `children: Markup` gets `.children(impl maud::Render)`.
- `class: Option<&str>` (or `Option<String>` on `#[derive(Props)]`) makes `.class("a")` append space-separated classes and generates `.class_if("a", cond)` and `.class_opt(opt)`. `id: Option<&str>` is an ordinary optional prop where `.id("x")` replaces the value. Without those fields, `.class()` and `.id()` fail to compile.

For larger components, group fields into a `#[derive(Props)]` struct. Use a shared reference when the renderer only reads the fields. The builder assembles the props and lends them to the render function; the caller still supplies individual attributes.

```rust
use sofi::prelude::*;

#[derive(Props)]
struct ActionButtonProps<'a> {
    label: &'a str,
    disabled: bool,
    children: Html,
}

#[component]
fn action_button(props: &ActionButtonProps<'_>) -> Html {
    html! {
        button disabled[props.disabled] {
            (props.label) (props.children)
        }
    }
}

let save = html! { action-button label="Save" { kbd { "Ctrl+S" } } };
```

Take props by value to move a field out of the struct. Both `props: NameProps<'_>` and a destructured `NameProps { ... }: NameProps<'_>` select the same builder:

```rust
use std::borrow::Cow;
use sofi::prelude::*;

#[derive(Props)]
pub struct SearchProps<'a> {
    pub query: Cow<'a, str>,
    pub disabled: bool,
}

#[component]
pub fn search_bar(SearchProps { query, disabled }: SearchProps<'_>) -> Markup {
    html! { input type="search" value=(query) disabled[disabled]; }
}
```

Call it from a template as `search-bar query=("Invoices");`.

Every prop is **required** at compile time unless its type is `Option<_>` or `bool`, it is named `children` or `attrs`, or it has `#[prop(default)]` (`Default::default()`) or `#[prop(default = expr)]`. Missing required props fail compilation (`` `notice-banner` is missing required prop `icon` ``). Setting a required prop twice keeps the last value.

### Automatic conversions, markup props and attribute forwarding syntax

Both `#[derive(Props)]` and `#[component]` accept `impl Into<T>` automatically for `String`, `Cow<'a, str>` and `Slot<'a>`, including optional values. Pass the original value directly: an explicit `.into()` can leave the target type ambiguous. Use `#[prop(into)]` to opt in for custom types.

```rust
use sofi::prelude::*;

#[derive(Props)]
pub struct RowProps<'a> {
    pub label: Slot<'a>,
    pub hint: Option<Slot<'a>>,
    pub children: Markup,
}

#[component]
pub fn field_row(RowProps { label, hint, children }: RowProps<'_>) -> Markup {
    html! {
        label {
            (label)
            @if let Some(hint) = hint { small { (hint) } }
            (children)
        }
    }
}

let row = html! {
    field-row label="Email" hint={ strong { "Required" } } {
        input type="email";
    }
};
```

On local components, `hint={ ... }` passes a Maud `Markup` value to the prop setter. Use `Markup` for markup only or `Slot<'a>` for both text and markup. Blocks support nested components and directives and use the surrounding schema and HTMX checks. The final block still supplies `children`. Use `hint=(expr)` to pass an existing value.

To forward attributes, declare `attrs: Attrs` and put `attrs=(attrs)` (or
`attrs=(props.attrs)`) on the receiving native or generated custom element. In
`html! { div { button.btn attrs=(attrs) { "Save" } } }` the button receives the
attributes and merges its own `class` and `style` with forwarded values.
The wrapper receives nothing. A `style={ color: "red"; }` block goes to a
declared `style: String` prop first, otherwise to `attrs`. To emit a literal
attribute named `attrs`, quote it: `"attrs"=(value)`. Without an `attrs` prop,
raw attributes on a local component fail to compile.

## Strict HTMX attribute checking

Enable `htmx` on Maud 0.27 or `maud-0-28` without default features on Maud 0.28.
Install the browser script [separately](packages.md). Choose how to activate checks:

- `sofi::slay!();` (or `sofi::slay!(pub);`) enables strict checks automatically when `htmx` or `maud-0-28` is enabled. For custom paths, use `sofi::include_ui!(crate::slay, "/elements.rs", htmx);` or `sofi::bind_maud!(crate::slay, htmx);`. Strict bindings also export `HxSwap`, `HxTriggers` and `hx_swap!` directly on `slay` unless a generated name takes precedence.
- `sofi::maud_html! { htmx; crate::slay; ... }` for one schema-checked template regardless of `slay::html!` mode.
- `html! { htmx; ... }` with `use sofi::prelude::*;` for native HTML and local components without a manifest.

Standalone `html!` and custom bindings without the `htmx` argument keep strict
HTMX and `data-*` checks off. Schema-declared attribute types (including manifest
`hx-swap` attributes) are checked in both modes.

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

To restrict `data-*` attributes against typos in strict mode, list allowed names under `[build]` in `sofi.toml`:

```toml
[build]
data-attributes = ["data-confirm", "data-id"]
```

In strict mode, `data-id=[Some("a")]` compiles while `data-di` suggests `data-id`. Omit the key to allow any `data-*` attribute, or set `[]` to reject all `data-*` attributes.

## Page assets

With [Cargo bundling](cargo-bundle.md), insert `(slay::head())`
once inside `head` (or `(slay::styles())` when a standalone module emits stylesheet links) and `(slay::scripts())` for deferred package scripts. Merge `slay::router()` into the Axum router.
See the [complete example](../../examples/lit-htmx/src/main.rs).

## Rendering and events

On Maud 0.27 and 0.28, `html!` returns `Html` and can consume non-`Clone`
values. Use `html_lazy!` to return a repeatable fragment instead. Its inputs
must remain available on every render. `display(value)` formats a `Display`
value as escaped text.

For repeated rows, return `impl ToHtml` from the row component and use
`html_lazy!` inside it. Each row then writes into the enclosing output.
An explicit `children: Html` field still collects its body into an owned
buffer, even if the surrounding template is lazy.

```rust
use sofi::prelude::*;

#[derive(Props)]
pub struct CardProps<'a> {
    pub title: &'a str,
    pub count: usize,
}

#[component]
pub fn stats_card(CardProps { title, count }: CardProps<'_>) -> impl ToHtml + '_ {
    html_lazy! { section { h2 { (title) } span { (display(count)) } } }
}

fn dashboard() -> Html {
    html! { stats-card title="Tasks" count=(3); }
}
```

Both `use sofi::prelude::*;` and `use slay::*;` provide this API.
On 0.27, `ToHtml` names Maud's `Render` trait and `Html` names `Markup`.
On 0.28, `ToHtml` and `Html` are native Maud types. Splice fragments with
`(fragment)` to keep templates portable across versions.
`#[prop(default = expr)]` only evaluates the expression for an omitted prop
and does not require the type to implement `Default`.

Strict templates check literal selectors, `sse-connect` and the syntax of
`sse-swap` lists. `hx-trigger` checks custom DOM events against the component
schema. Server event names in `sse-swap` need no DOM declaration.
Embed already serialized JSON with `(json_script(Some("settings"), json))`.
