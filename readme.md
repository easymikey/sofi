# sofi

sofi turns a Custom Elements Manifest (`custom-elements.json`) into Rust: a struct per element whose `Display` writes the element's HTML, enums for literal unions, typed event details and, on request, `maud::Render` impls or Dioxus and leptos components. Run `sofi gen` once, commit the generated file, and build without Node.

## Install

```sh
cargo install sofi
```

The binary is called `sofi`. The library is `sofi-core` (`sofi_core::{Elements, Plan}`) for build scripts and tools.

sofi needs Rust 1.99 or newer (`rust-version` in `Cargo.toml`).

## Quick start

Start with `sofi init`: it asks which library to add (a package from a registry, or a folder), the backend, where to put the code and whether `build.rs` regenerates it or you commit the generated file, then runs `sofi add`. Pass `sofi init @acme/ui-kit --backend maud` to skip questions; without a terminal every other question takes its default.

The examples below call `sofi gen` on a manifest directly. Every example uses Shoelace 2.20.1 (`npm install @shoelace-style/shoelace`, which ships `dist/custom-elements.json`).

### core: HTML strings, no dependencies

```sh
sofi gen node_modules/@shoelace-style/shoelace/dist/custom-elements.json -o src/shoelace.rs --only 'sl-*'
```

With `mod shoelace;` in the crate root (or `include!(concat!(env!("OUT_DIR"), "/elements.rs"))` from a build script):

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
    script_tags(&[Tag::SlDialog])
    // a script per module: dialog, icon-button, icon
}
```

The generated `Tag` enum has a variant per element and per tag the elements render internally, and `script_tags(&[Tag::SlDialog])` writes one `<script type="module">import "…";</script>` per module those tags need (resolved by the page's import map: `importmap()` writes it, `sofi vendor` vendors the files), dependencies included (`module_imports` returns the module paths). `Tag::name` gives the tag as the page writes it. With `--types`, the manifest's `package.json` turns module paths into import specifiers such as `@shoelace-style/shoelace/dist/components/dialog/dialog.js`.

Generated code carries no `#[allow]` or `#[expect]`. A crate that uses only some elements gets `dead_code` warnings; silence them where the module is declared, with `#[allow(dead_code)] mod shoelace;` (or `[lints.rust] dead_code = "allow"` in `Cargo.toml`), or generate with `--layout features` and enable only the elements you use. Elements the manifest deprecates make the generated code use deprecated items: allow `deprecated` the same way.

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

## Regenerate on change

With `sofi` in `build.rs`, cargo reruns it when the manifest changes (`cargo::rerun-if-changed`), so nothing more is needed. For committed files, run `sofi gen` from a watcher.

- maud: `watchexec -w custom-elements.json -- sofi gen`, or a bacon job with `command = ["sofi", "gen"]` and `watch = ["custom-elements.json"]` (bacon watches `Cargo.toml`, `src`, `tests`, `examples`, `benches` and `build.rs` by default).
- Leptos: add the manifest to `watch-additional-files` in the `[package.metadata.leptos]` section, and `cargo leptos watch` rebuilds when it changes.
- Dioxus: add the manifest to `watch_path` under `[web.watcher]` in `Dioxus.toml` (keep `"src"` in the list), and `dx serve` rebuilds when it changes.

## Known limitations

- `view!` and `rsx!` bodies in generated leptos and Dioxus code are formatted on one line, since prettyplease does not format macro bodies.
- `from_event` reads only event details that are flat objects of strings, numbers and booleans.

## Documentation

Reference:

- [CLI](docs/reference/cli.md)
- [sofi.toml](docs/reference/sofi-toml.md)
- [Type mapping](docs/reference/type-mapping.md)
- [Errors](docs/reference/errors.md)

Explanation:

- [The public API](docs/explanation/api.md)
- [Server render](docs/explanation/server-render.md)

The full list is in [docs/index.md](docs/index.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
