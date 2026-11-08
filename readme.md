# sofi

sofi turns a Custom Elements Manifest (`custom-elements.json`) into Rust: a struct per element whose `Display` writes the element's HTML, enums for literal unions, typed event details and, on request, `maud::Render` impls or Dioxus and leptos components. Run `sofi gen` once, commit the generated file, and build without Node.

## Install

```sh
cargo install sofi-cli
```

The binary is called `sofi`. The library is `sofi-core` (`sofi_core::generate_with`) for build scripts and tools.

## Quick start

Every example uses Shoelace 2.20.1 (`npm install @shoelace-style/shoelace`, which ships `dist/custom-elements.json`).

### core: HTML strings, no dependencies

```sh
sofi gen node_modules/@shoelace-style/shoelace/dist/custom-elements.json -o src/shoelace.rs --tags 'sl-*'
```

With `mod shoelace;` in the crate root (a binary crate that uses only some elements keeps `dead_code` quiet with `mod shoelace { #![allow(dead_code)] include!("shoelace.rs"); }` instead, or with `include!(concat!(env!("OUT_DIR"), "/elements.rs"))` from a build script):

```rust
use shoelace::{SlButton, SlButtonVariant, Tag, script_tags};

fn save_button() -> String {
    SlButton::new()
        .variant(SlButtonVariant::Primary)
        .disabled(true)
        .children("Save")
        .to_string()
    // <sl-button variant="primary" disabled>Save</sl-button>
}

fn page_scripts() -> String {
    script_tags(&[Tag::SlDialog], "/assets")
    // a script per module: dialog, icon-button, icon
}
```

The generated `Tag` enum has a variant per element and per tag the elements render internally, and `script_tags(&[Tag::SlDialog], "/assets")` writes one `<script type="module">` per module those tags need, dependencies included (`module_imports` returns the module paths). `Tag::name` gives the tag as the page writes it. With `--package`, the manifest's `package.json` turns module paths into import specifiers such as `@shoelace-style/shoelace/dist/components/dialog/dialog.js`.

### maud

```sh
sofi gen custom-elements.json -o src/shoelace.rs --backend maud
```

```rust
use shoelace::{SlButton, SlButtonVariant};

fn ready() -> maud::Markup {
    maud::html! {
        p { "Ready?" }
        (SlButton::new().variant(SlButtonVariant::Danger).children(maud::html! { "Go" }))
    }
}
```

### leptos

```sh
sofi gen custom-elements.json -o src/shoelace.rs --backend leptos
```

```rust
use leptos::prelude::*;
use shoelace::{SlButtonVariant, components::SlButton};

/// A save button that turns red on focus.
#[component]
pub fn Save() -> impl IntoView {
    let (variant, set_variant) = signal(SlButtonVariant::Primary);
    view! {
        <SlButton
            variant=variant
            on_sl_focus=move |_event: web_sys::CustomEvent| set_variant.set(SlButtonVariant::Danger)
            prefix=|| view! { <b>"+"</b> }
        >
            "Save"
        </SlButton>
    }
}
```

The leptos output needs `leptos`, `wasm-bindgen`, `js-sys` and `web-sys`.

### dioxus

```sh
sofi gen custom-elements.json -o src/shoelace.rs --backend dioxus
```

```rust
use dioxus::prelude::*;

/// Counts how often the alert was shown.
#[component]
pub fn Alert() -> Element {
    let mut shown = use_signal(|| 0);
    rsx! {
        shoelace::components::SlAlert {
            open: true,
            on_sl_show: move |_event: web_sys::CustomEvent| shown += 1,
            "Shown {shown} times"
        }
    }
}

/// A typed event detail.
#[must_use]
pub fn shown_tab(event: &web_sys::CustomEvent) -> Option<String> {
    shoelace::SlTabGroupSlTabShowDetail::from_event(event).map(|detail| detail.name)
}
```

## Type mapping

Attribute, property and event detail types are parsed from the manifest's type text and resolved against the package's `.d.ts` files.

| TypeScript | Rust |
| --- | --- |
| `string` | `String` |
| `number` | `f64` |
| `boolean` | `bool` (a boolean attribute) |
| `'a' \| 'b'` | enum with `as_str` |
| `number \| 'auto'` and other mixed unions | enum with a `Number(f64)` or `Text(String)` variant |
| `T \| undefined`, `T \| null`, optional | `Option<T>` |
| `T[]`, `readonly T[]`, `Array<T>` | `Vec<T>`, written as JSON |
| `[A, B?, ...C[]]` | tuple struct, optional elements as `Option`, the rest as a spread field |
| `{ a: string }`, interfaces | struct, written as JSON |
| `Record<string, T>`, index signatures | `BTreeMap<String, T>`, written as a JSON object |
| TS `enum` | enum named after the members |
| generic types with concrete arguments, or defaults for missing ones | the instantiated struct or enum |
| `CustomEvent<T>` | event variant with a detail type `T` |
| DOM and other JS-only types (`HTMLElement`, `Date`) | a property set on the client only |
| anything else | `Unknown`, counted in a diagnostic |

## Server render

The `Display` and `maud::Render` output writes attributes only: an element's HTML is its tag, its attributes and its slotted children. JS properties without an attribute and event listeners exist only in the browser, so the server render cannot set or attach them; the leptos and Dioxus components set read-write properties and attach `on_<event>` handlers on the client.

## CLI

```text
Write a Rust module for each custom-elements.json

Usage: sofi gen [OPTIONS] --output <OUTPUT> <MANIFESTS>...

Arguments:
  <MANIFESTS>...  Paths to custom-elements.json files

Options:
  -o, --output <OUTPUT>              Output directory, or a `.rs` file when there is one manifest
      --package <PACKAGE>            Directory the manifest's module paths are relative to, searched for `.d.ts` files; default: `types` in package.json next to the manifest, else the manifest's directory
      --tags <TAGS>                  Only elements whose tag matches one of these `*` globs
      --exclude-tags <EXCLUDE_TAGS>  Skip elements whose tag matches one of these `*` globs
      --check                        Write nothing; exit 1 with a diff for outputs that differ from the generated code
      --backend <BACKEND>            What the generated code plugs into: `maud` adds `maud::Render`, `dioxus` a component per element, `leptos` a module of leptos components [default: html] [possible values: html, maud, dioxus, leptos]
  -q, --quiet                        Print no diagnostics
  -h, --help                         Print help

Examples:
  sofi gen custom-elements.json -o src/elements.rs
  sofi gen a.json b.json -o src/generated/ --tags 'sl-*' --check
```

## Known limitations

- `view!` and `rsx!` bodies in generated leptos and Dioxus code are formatted on one line, since prettyplease does not format macro bodies.
- `from_event` reads only event details that are flat objects of strings, numbers and booleans.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
