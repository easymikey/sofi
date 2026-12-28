---
name: sofi-maud
description: "Write typed Sofi Maud templates with sofi::ui!(htmx) or sofi::ui!(pub htmx), bind schemas, use CSS tokens and ui::Theme, implement kit-* / *-kit-* / *-ui-* components with Props, and check hx-* attributes. For Cargo.toml setup and asset delivery use sofi-setup."
---

Inspect the consuming crate's `Cargo.toml`, `build.rs`, and `sofi::ui!` / `include_ui!` wiring first. Match the `sofi` crate version across `[dependencies]` and `[build-dependencies]`. For the step-by-step drop-in guide, see [Axum + Maud + HTMX drop-in playbook](docs/guides/axum-maud-htmx.md).

## 1. Bind the schema

- **Cargo-owned `OUT_DIR/ui.rs` (single library):** put `sofi::ui!(htmx);` (or `sofi::ui!();` without strict `hx-*` checks) at the app crate root, or `sofi::ui!(pub htmx);` in a shared workspace UI crate to expose `pub mod ui` across sibling crates.

```rust
sofi::ui!(htmx);
use ui::prelude::*;

async fn page() -> Markup {
    html! {
        html lang="en" class=(ui::Theme::Day.as_str()) {
            head {
                (ui::bundle_head_markup())
                (ui::scripts_markup())
            }
            body {
                sl-button variant=(ui::SlButtonVariant::Primary) { "Save" }
            }
        }
    }
}
```

- **Multiple libraries or custom filename:** bind each library inside its own module with `sofi::include_ui!(crate::ui::lib_shoelace_style_shoelace, htmx);` (or pass a filename such as `"/widgets.rs"`), then splice `(other::html! { ... })`.
- **Single-manifest `build.rs`:** call `sofi::maud::build("../ui/custom-elements.json")` with `features = ["maud"]` on `[build-dependencies]`, then bind via `sofi::include_ui!(crate::ui, "/elements.rs", htmx);` (or `include!` + `sofi::bind_maud!(crate::ui, htmx)`).
- Import one prelude per scope: `use crate::ui::prelude::*;` (or `use acme_ui::ui::prelude::*;`) for Web Components, or `use sofi::prelude::*;` for native HTML and local components only. Qualified `sofi::html!` never uses a schema; `maud::html!` bypasses checks.
- Match manifest attributes: use `(expr)` for typed values and generated enums, bare flags for `true`, `disabled=[cond]` for conditional booleans, `title=[opt]` for optional globals, and `.base.active[cond]` for conditional classes.

## 2. CSS tokens and themes

- CSS custom properties declared in bundled/token stylesheets (e.g. `--kit__bg-success1: green`) generate `&str` constants in `ui::tokens::*` holding `"var(--kit__bg-success1)"` (prefix up to `__` is stripped from the Rust constant name).
- CSS theme classes (`.theme-day`, `.theme-night`, `.theme-ocean`) generate `ui::Theme` variants (`ui::Theme::Day`, `ui::Theme::Night`, `ui::Theme::Ocean`) whose `.as_str()` and `Display` return the class name without `.`.
- Use typed inline `style={ ... }` blocks inside `html!`:

```rust
html! {
    div style={ color: ui::tokens::NOTICE_COLOR; padding: "8px"; } { "Notice" }
}
```

## 3. rust-analyzer completion

Run `cargo build` first so `OUT_DIR` schema bindings exist. Inside `html!`, type prefixes and request completion one hyphen-separated segment at a time (e.g. `div cl` -> `div class`, `sl-but` -> `sl-button`, `sl-button va` -> `sl-button variant`).

## 4. Local Rust components (`kit-*`, `*-kit-*`, `*-ui-*`)

Sofi resolves three local component tag families in caller scope (PascalCase builder from the suffix after the namespace):

| Tag family | Resolved Rust module & type | Example |
| --- | --- | --- |
| `kit-*` | `kit::<PascalCase>` | `kit-action` -> `kit::Action` |
| `*-kit-*` | `<prefix>_kit::<PascalCase>` | `acme-kit-document-table` -> `acme_kit::DocumentTable` |
| `*-ui-*` | `<prefix>_ui::<PascalCase>` | `acme-ui-setting-row` -> `acme_ui::SettingRow` |

```rust
mod acme_kit {
    use std::borrow::Cow;
    use sofi::prelude::*;

    #[derive(Props)]
    pub struct DocumentTableProps<'a> {
        pub title: Cow<'a, str>,
        #[prop(default = 20)]
        pub page_size: u16,
        pub compact: bool,
        pub class: Option<&'a str>,
        pub attrs: Attrs,
    }

    #[component]
    pub fn document_table(props: DocumentTableProps<'_>) -> Markup {
        props.attrs.apply(html! {
            section class=[props.class] data-page-size=(props.page_size) {
                h2 { (props.title) }
            }
        })
    }
}
```

- Call `html! { acme-kit-document-table title=(Cow::Borrowed("Invoices")) compact hx-get="/rows"; }`.
- Props must implement `Clone`. Parameters without `Option<_>`, `bool`, `children: Markup`, or `#[prop(default)]` / `#[prop(default = expr)]` are compile-time required. Add `#[prop(into)]` to accept `impl Into<T>`.
- Forward raw attributes (`hx-*`, `data-*`, `aria-*`, `style`) through `attrs: Attrs` with `attrs.apply(...)` (returns `Markup`) or `attrs.try_apply(...)` (returns `Result<Markup, sofi::components::ApplyError>` and merges `class`/`style` with an existing root attribute). Use `children: Markup` to accept a `{ ... }` body.

## 5. Strict `hx-*` and `data-*` checking

Enable `features = ["htmx"]` on `sofi` **and** opt into strict mode (`sofi::ui!(htmx)`, `sofi::ui!(pub htmx)`, `sofi::include_ui!(..., htmx)`, `sofi::bind_maud!(..., htmx)`, `sofi::maud_html! { htmx; ... }`, or `html! { htmx; ... }`). Strict mode validates:

- `hx-*` attribute names (with typo suggestions) and exact `data-*` allowlists when `[package.metadata.sofi.build].data-attributes` is configured.
- `hx-swap` literals (style, `swap:`/`settle:` intervals, `transition:`/`ignoreTitle:`/`focus-scroll:` booleans, `scroll:`/`show:` directions). Use `sofi::hx_swap!("innerHTML swap:100ms")` for compile-time constants and `sofi::HxSwap` (`(swap)` / `[opt_swap]`) for runtime values.
- `hx-target` (nonempty target; `closest`, `find`, `global` require operands), `hx-trigger` (comma-separated events or `every` intervals, checked modifiers, `sofi::HxTriggers` for runtime), `hx-boost` (`true` or `false`), and `hx-sync` (`target[:drop|abort|replace|queue [first|last|all]]`).
- Validate dynamic non-swap values explicitly with `sofi::htmx::Attribute::Trigger.validate(input)?`.

## Verify

Run `cargo check` and render tests for affected templates, verifying rendered root tags, children, forwarded attributes, and HTMX fragment responses. Fix schema or prop mismatches at the source rather than switching to `maud::html!`.
