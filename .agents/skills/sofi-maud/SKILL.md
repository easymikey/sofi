---
name: sofi-maud
description: "Write typed Maud templates, local components, props and slots, schema bindings, HTMX and SSE attributes, and lazy fragments on Maud 0.27 or 0.28."
---

1. Check Maud versions and the schema binding. For local components alone, write `use sofi::prelude::*;`. With `sofi::slay!();`, write `use slay::*;` at the crate root and import explicit items such as `use crate::slay::{Html, Props, component, html};` in submodules. For a shared UI crate, export `sofi::slay!(pub);` and import `use acme_ui::slay::*;` downstream. Import one `html!` per scope. If a builder shadows a runtime type, alias that type from `sofi::prelude`.
2. Use lowercase template tags such as `html! { sl-button variant="danger" { "Delete" } }`. Every non-manifest hyphenated tag `<foo-bar>` resolves 1-to-1 to `foo_bar` in the current Rust scope (`#[component] fn foo_bar(...)` or `use path::foo_bar;`). String literals on manifest union attributes lower to typed enum variants at compile time.
3. Use positional parameters for small components or `#[derive(Props)]` (including struct destructuring `fn table(TableProps { rows, title }: TableProps<'_>)`) for larger inputs. Pass strings directly for `String`, `Cow` and `Slot`; reserve `#[prop(into)]` for custom conversions. Use `#[prop(default = expr)]` for lazy defaults. Eager `html!` templates can consume props; borrow values for repeatable `html_lazy!` fragments.
4. Declare keyword props as raw Rust identifiers (`r#type`) and use `type="submit"` in templates. Treat `once` and `only` as props. Declared `role`, `slot` and `style` props take priority over forwarding. Forward remaining attributes with `attrs=(attrs)` (or `attrs=(props.attrs)`) on the receiving native element.
5. Check custom `hx-trigger` events against the schema and `sse-swap` names against the server stream. For serialized JSON use `json_script(Some("settings"), json)`.
6. Run `cargo check` in the consumer. For a type error, inspect the original prop or attribute span and the generated setter signature.
