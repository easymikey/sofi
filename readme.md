# sofi

sofi turns the Custom Elements Manifest (`custom-elements.json`) of a web component library into Rust: a struct per element whose `Display` writes the element's HTML, enums for literal unions, typed event details and, per backend, `maud::Render` impls or Dioxus and leptos components.

## Why

A Rust server that renders web components writes their tags, attributes and slots as strings, and a typo shows up only in the browser. sofi generates the types from the manifest the library already ships, so the compiler checks the markup. It reads libraries from an npm registry or a folder, pins them in `sofi.toml` and copies their JavaScript into a directory your server serves, without Node or `node_modules`.

## Features

- `sofi init` takes a library, a backend and an output from its arguments and flags, then adds it to `sofi.toml`.
- `sofi add`, `sofi remove` and `sofi update` manage libraries from public and private registries, or from a folder.
- `sofi gen` writes the code for the backends `html`, `maud`, `leptos` and `dioxus`, as one file or a module per element.
- A build script regenerates the code on every manifest change.
- `sofi vendor` copies the library's JavaScript and the generated import map points at it.
- `sofi why` shows which entries of `[dependencies]` pull a package in.
- `sofi outdated` shows which pins are behind the newest version.
- `sofi audit` shows the advisories a registry has for the pinned packages.
- `sofi.toml` can also live in `[package.metadata.sofi]` of `Cargo.toml`: every command reads it there, and `sofi add`, `remove`, `update` and `prune` edit it there.
- `sofi pins` lists the pinned versions of the config.
- `sofi prune` drops the pins no entry needs any more.
- `sofi diff` shows what an update breaks, and `sofi lint` checks HTML and maud markup against the manifest.

## Install

```sh
cargo install sofi-cli
```

Shell completions: `sofi completions <bash|zsh|fish|elvish|powershell>` prints the script, `sofi man [command]` the man page.

The binary is called `sofi`; the `sofi` crate is the library. A build script uses the `sofi` crate as a library (see [Regenerate from build.rs](docs/how-to/regenerate-from-build-rs.md)). sofi needs Rust 1.88 or newer.

## Quick start

In a Rust project, start with `sofi init <library>`, a package from a registry or a folder. It asks nothing: the flags choose the backend, the output file, and whether `build.rs` regenerates the code or you commit the generated file, and each has a default:

```sh
sofi init @acme/ui-kit --backend maud
```

`sofi init` adds the library to `sofi.toml`, pins its packages and fetches them into the cache. Then generate the code and copy the JavaScript where the server serves it:

```sh
sofi gen
sofi vendor static/vendor
```

A library from a private registry needs the registry for its scope and a token. `--registry` writes the scope line to `.npmrc`; sofi never writes a token, so add the token line yourself and set `NPM_TOKEN` in the environment:

```sh
sofi add @acme/ui-kit --registry https://npm.acme.dev/
echo '//npm.acme.dev/:_authToken=${NPM_TOKEN}' >> .npmrc
```

With `mod ui_kit;` in the crate root, a maud page puts `(import_map_markup())` and `(script_tags_markup(&[Tag::UiButton]))` in its head and renders `(UiButton::new().children(html! { "Save" }))` in its body. The [tutorial](docs/tutorial/web-components-to-maud.md) walks through the whole path. A crate that uses only some elements gets `dead_code` warnings: see [Silence dead-code warnings](docs/how-to/silence-dead-code-warnings.md).

With `sofi init --build-rs`, sofi writes a `build.rs` that calls `sofi::maud::build` with the manifest path, and the crate includes the code from `OUT_DIR`: see [Regenerate from build.rs](docs/how-to/regenerate-from-build-rs.md).

## Backends

`sofi gen` also takes a manifest with `--manifest`. The examples below use the manifest of Shoelace 2.20.1 (`dist/custom-elements.json` in its package).

### html: strings, no dependencies

```sh
sofi gen --manifest custom-elements.json -o src/shoelace.rs --only 'sl-*'
```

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

The generated `Tag` enum has a variant per element and per tag the elements render internally. `script_tags(&[Tag::SlDialog])` writes one `<script type="module">import "…";</script>` per module those tags need, element dependencies included (`module_imports` returns the module paths). The page's import map resolves them: `import_map()` writes it, `sofi vendor` copies the files. `Tag::name` gives the tag as the page writes it. With `--types`, the manifest's `package.json` turns module paths into import specifiers such as `@shoelace-style/shoelace/dist/components/dialog/dialog.js`.

### maud

```sh
sofi gen --manifest custom-elements.json -o src/shoelace.rs --backend maud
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
sofi gen --manifest custom-elements.json -o src/shoelace.rs --backend leptos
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
sofi gen --manifest custom-elements.json -o src/shoelace.rs --backend dioxus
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
    shoelace::SlTabGroupTabShowDetail::from_event(event).map(|detail| detail.name)
}
```

## Regenerate on change

With `sofi` in `build.rs`, cargo reruns it when the manifest changes (`cargo::rerun-if-changed`). For committed files, run `sofi gen` from a watcher.

- maud: `watchexec -w custom-elements.json -- sofi gen`, or a bacon job with `command = ["sofi", "gen"]` and `watch = ["custom-elements.json"]` (bacon watches `Cargo.toml`, `src`, `tests`, `examples`, `benches` and `build.rs` by default).
- Leptos: add the manifest to `watch-additional-files` in the `[package.metadata.leptos]` section, and `cargo leptos watch` rebuilds when it changes.
- Dioxus: add the manifest to `watch_path` under `[web.watcher]` in `Dioxus.toml` (keep `"src"` in the list), and `dx serve` rebuilds when it changes.

## Known limitations

- `view!` and `rsx!` bodies in generated leptos and Dioxus code are formatted on one line, since prettyplease does not format macro bodies.
- `from_event` reads only event details that are flat objects of strings, numbers and booleans.

## Documentation

- [Tutorial](docs/tutorial/web-components-to-maud.md): from a web components library to maud markup.
- How-to guides: [private registry](docs/how-to/private-registry.md), [library from a folder](docs/how-to/library-from-a-folder.md), [update a library](docs/how-to/update-a-library.md), [regenerate from build.rs](docs/how-to/regenerate-from-build-rs.md), [silence dead-code warnings](docs/how-to/silence-dead-code-warnings.md), [use a library bundle](docs/how-to/use-a-library-bundle.md).
- Reference: [CLI](docs/reference/cli.md), [sofi.toml](docs/reference/sofi-toml.md), [type mapping](docs/reference/type-mapping.md), [errors](docs/reference/errors.md), [glossary](docs/reference/glossary.md).
- Explanation: [the public API](docs/explanation/api.md), [server render](docs/explanation/server-render.md).
- [API on docs.rs](https://docs.rs/sofi).

The full list is in [docs/index.md](docs/index.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
