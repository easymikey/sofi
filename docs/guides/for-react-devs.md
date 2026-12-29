# From React and TypeScript to Sofi

Sofi brings component composition, typed props and IDE completion to server-rendered Maud templates without a Virtual DOM or client hydration bundle.
The server renders HTML directly into an output buffer, HTMX swaps server fragments over HTTP or SSE, and standard Web Components own browser-local interactivity.

## Concept map

| React and TypeScript | Sofi, Maud and HTMX |
| --- | --- |
| `<ActionButton label="Save" />` | `action-button label="Save";` |
| `import { InvoiceCard } from "./billing"` | `use crate::billing::invoice_card;` |
| `function Badge({ text, solid = false }: Props)` | `#[component] fn status_badge(text: &str, solid: bool)` or destructured `#[derive(Props)]` |
| `variant: "primary" \| "danger"` | `sl-button variant="danger"` checked at compile time against `SlButtonVariant` |
| `children: ReactNode` | `children: Html` (or `Markup`) for the trailing `{ ... }` block |
| `header={<strong>Total</strong>}` | `Slot<'a>` prop accepting `header="Total"` or `header={ strong { "Total" } }` |
| `{...rest}` attribute spreading | `attrs: Attrs` forwarded onto the target element via `attrs=(attrs)` |
| `useState` + `fetch` | Axum route returning a fragment + checked `hx-get`, `hx-post`, `hx-target` and `hx-swap` |
| Client widget (dialog, tabs, date picker) | Custom Element from `sofi.toml` checked against `custom-elements.json` or `.d.ts` |

## Two ways to write component props

Keep small components as plain Rust functions with positional parameters.
Every hyphenated tag that is not in the bound Web Component manifest resolves 1-to-1 (`-` to `_`) to a function in the current Rust scope:

```rust
use sofi::prelude::*;

#[component]
pub fn action_button(
    label: String,
    #[prop(default = "button")] kind: &'static str,
    disabled: bool,
    attrs: Attrs,
) -> Html {
    html! {
        button r#type=(kind) disabled[disabled] attrs=(attrs) { (label) }
    }
}

fn toolbar() -> Html {
    html! {
        action-button label="Refresh" hx-get="/items" hx-target="#items";
    }
}
```

When a component has many inputs, group them in a `#[derive(Props)]` struct and destructure it in the function signature, matching React component ergonomics without long parameter lists:

```rust
use std::borrow::Cow;
use sofi::prelude::*;

#[derive(Props)]
pub struct SearchBarProps<'a> {
    pub query: Cow<'a, str>,
    #[prop(default = "Search...")]
    pub placeholder: &'a str,
    pub disabled: bool,
    pub attrs: Attrs,
}

#[component]
pub fn search_bar(
    SearchBarProps { query, placeholder, disabled, attrs }: SearchBarProps<'_>,
) -> Html {
    html! {
        input type="search" name="q" value=(query)
            placeholder=(placeholder) disabled[disabled] attrs=(attrs);
    }
}
```

Prop rules stay consistent across both forms:

- Every prop is required at compile time unless its type is `Option<T>` or `bool`, its name is `children` or `attrs`, or it carries `#[prop(default)]` or `#[prop(default = expr)]`.
- Default expressions run lazily only when the caller omits the prop.
- `String`, `Cow<'a, str>` and `Slot<'a>` props accept `&str` literals automatically without `.into()` at the call site. Add `#[prop(into)]` for custom types.
- For `Option<T>`, pass `prop=(value)` for `Some(value)` or `prop=[maybe_value]` for an `Option<T>`. For `bool`, write `disabled` for `true` or `disabled[flag]` for a runtime boolean.

## Organize components across folders

Sofi uses ordinary Rust modules and `use` imports instead of global tag registries or namespace tables.
Looking at the top of a file tells you where every custom tag in its templates comes from:

```rust
// src/main.rs
sofi::slay!();

mod billing;
mod layout;

use billing::invoice_card;
use layout::page_shell;
use slay::*;

fn page() -> Html {
    html! {
        page-shell title="Billing" {
            invoice-card number="INV-42" amount_cents=(12_500) paid;
            sl-button variant="primary" { "Download PDF" }
        }
    }
}
```

Inside submodules, import the items you need from `crate::slay`:

```rust
// src/layout.rs
use crate::slay::{Html, Props, component, html};

#[derive(Props)]
pub struct PageShellProps<'a> {
    pub title: &'a str,
    pub children: Html,
}

#[component]
pub fn page_shell(PageShellProps { title, children }: PageShellProps<'_>) -> Html {
    html! {
        main.container {
            h1 { (title) }
            (children)
        }
    }
}
```

Because `page-shell` lowers to `page_shell()` with per-word source spans, `rust-analyzer` provides hover docs, Go to Definition, auto-import suggestions and prop completion directly inside `html!`.
For a shared UI crate in a Cargo workspace, invoke `sofi::slay!(pub);` in the UI crate and write `use acme_ui::slay::*;` in downstream services.

## Slots, markup props and attribute forwarding

Use `children: Html` for the trailing `{ ... }` body and `Slot<'a>` for named props that accept either plain text (`subtitle="Overview"`) or nested Maud markup (`subtitle={ em { "Overview" } }`):

```rust
use sofi::prelude::*;

#[derive(Props)]
pub struct PanelProps<'a> {
    pub heading: Slot<'a>,
    pub actions: Option<Slot<'a>>,
    pub class: Option<&'a str>,
    pub attrs: Attrs,
    pub children: Html,
}

#[component]
pub fn app_panel(
    PanelProps { heading, actions, class, attrs, children }: PanelProps<'_>,
) -> Html {
    html! {
        section.panel class=[class] attrs=(attrs) {
            header {
                h2 { (heading) }
                @if let Some(actions) = actions { div.actions { (actions) } }
            }
            (children)
        }
    }
}
```

Calling `app-panel.featured heading="Team" actions={ button { "Invite" } } hx-get="/team" { ... }` merges `.panel`, `.featured` and any `class` or `style` inside `attrs` in one compile-time write pass without reparsing HTML at runtime.

## Web Components and string union types

Design-system packages declared in `sofi.toml` generate typed Rust builders and enums from `custom-elements.json` or TypeScript `.d.ts` files.
Union string attributes accept string literals directly at zero runtime cost:

```rust
// Checked at compile time against SlButtonVariant:
html! { sl-button variant="danger" size="small" { "Delete" } }

// Dynamic enum values use parentheses:
html! { sl-button variant=(current_variant) { "Save" } }
```

A typo such as `variant="dnager"` or `sl-buton` fails `cargo check` with a `did you mean` suggestion.

## Eager `Html` versus lazy streaming `ToHtml`

`html!` renders immediately into an owned `Html` buffer and can consume non-`Clone` props by value.
When a fragment renders multiple times (for example in an initial page and an SSE broadcast) or streams directly into a parent buffer without intermediate allocation, return `impl ToHtml` with `html_lazy!`:

```rust
use sofi::prelude::*;

#[component]
pub fn metric_pill(label: &str, value: usize) -> impl ToHtml + '_ {
    html_lazy! {
        span.pill { (label) ": " (display(value)) }
    }
}
```

Use `(display(value))` to format any `Display` type as escaped text on both Maud 0.27 and Maud 0.28.

## Server state with HTMX and SSE

Replace client `useEffect` data fetching with Axum routes that return Maud fragments:

1. Enable `features = ["htmx"]` on `sofi`. `sofi::slay!()` activates strict compile-time validation for `hx-*` attribute names, `hx-swap` modifiers, `hx-target` selectors, `hx-sync` strategies, custom DOM events in `hx-trigger` and configured `[build].data-attributes`.
2. Return full pages with `(slay::head())` and `(slay::scripts())` from page routes, and return bare component fragments from HTMX endpoints.
3. Push background updates over Server-Sent Events with `sofi::sse::event` and `sse-swap`.
4. Pass initial structured data to client scripts with `(json_script(Some("boot-data"), serialized_json))`.

See the [Document search example](../../examples/document-search/) for a complete Axum + `#[derive(Props)]` + Web Component + HTMX application, and the [template guide](backends.md) for the full attribute reference.
