# Sofi for React & TypeScript Developers

If you build UIs in React and TypeScript, Sofi gives you typed components, editor completions, scoped styling, and bundled Web Components in Rust—using **Maud + HTMX + Axum** instead of a Node.js toolchain or client-side virtual DOM.

## Mental-model map

| React / TypeScript | Sofi + Maud + HTMX + Axum | Notes |
| --- | --- | --- |
| JSX (`<div>...</div>`) | `html! { div { ... } }` | Checked at compile time; `rust-analyzer` completes HTML and Web Component tags/attrs. |
| `type Props` + component fn | `#[derive(Props)]` + `#[component]` | Missing required props fail `cargo check` at compile time. |
| `{...rest}` & `className` | `Attrs` + `.apply(...)` / `.try_apply(...)`, `class: Option<&'a str>`, `.foo[cond]` | `Attrs` forwards `hx-*`, `data-*`, `aria-*`, and `style`; `try_apply` merges `class` and `style`. |
| `children: ReactNode` | `children: Markup` (and `SlotText<'a>` / `render_fn` for streaming) | Spliced directly into Maud's `String` buffer with zero virtual-DOM diffing. |
| `package.json` + Vite / esbuild | `[package.metadata.sofi]` + `sofi.lock` + `sofi::build::sync_used_bundle_axum()` | Tree-shakes ESM via Oxc in `build.rs` with `sha512` pins—no Node.js, no `.npmrc`. |
| `useState` + `fetch()` | `hx-get` / `hx-post`, `hx-target`, `hx-swap`, `hx-trigger` + Axum handler | Server owns state and returns `Markup` fragments; `htmx;` validates `hx-*` at compile time. |
| `EventSource` listener | `hx-ext="sse"` + `sofi::sse::event("row", &markup)` | Multi-line `Markup` is automatically framed with per-line `data:` prefixes. |
| Vite HMR | Built-in debug `/__sofi_reload` | `ui::assets_router()` + `ui::bundle_head_markup()` reload the browser on server restart (`#[cfg(debug_assertions)]` only). |

---

## Before & after: component + live search form

### Before: React + TypeScript

```tsx
// SearchCard.tsx
import { useEffect, useState, type ComponentPropsWithoutRef, type ReactNode } from "react";

type CardProps = {
  title: string;
  highlighted?: boolean;
  children?: ReactNode;
} & ComponentPropsWithoutRef<"section">;

function Card({ title, highlighted = false, className = "", children, ...rest }: CardProps) {
  return (
    <section className={`card ${highlighted ? "is-highlighted" : ""} ${className}`} {...rest}>
      <h2>{title}</h2>
      {children}
    </section>
  );
}

export function DocumentSearch() {
  const [query, setQuery] = useState("");
  const [rows, setRows] = useState<string[]>([]);

  useEffect(() => {
    const controller = new AbortController();
    const timer = setTimeout(async () => {
      const res = await fetch(`/results?q=${encodeURIComponent(query)}`, { signal: controller.signal });
      setRows(await res.json());
    }, 250);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [query]);

  return (
    <Card title="Documents" highlighted data-testid="search-card">
      <input
        type="search"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Filter documents…"
      />
      <ul>{rows.map((row) => <li key={row}>{row}</li>)}</ul>
    </Card>
  );
}
```

### After: Sofi + Maud + HTMX + Axum

No `package.json`, no `node_modules`, no `.npmrc`, and no `use maud::DOCTYPE;` import (`DOCTYPE` and `PreEscaped` are already re-exported in `ui::prelude::*` and `sofi::prelude::*`):

```toml
# Cargo.toml
[dependencies]
axum = "0.8"
maud = { version = "0.27", features = ["axum"] }
serde = { version = "1", features = ["derive"] }
sofi = { version = "0.8", features = ["htmx"] }

[build-dependencies]
sofi = { version = "0.8", default-features = false, features = ["axum", "maud"] }

[package.metadata.sofi]
registry = "https://registry.npmjs.org/"

[package.metadata.sofi.dependencies]
"@shoelace-style/shoelace" = "2.20.1"
"htmx.org" = "2.0.11"
```

```rust
// build.rs
fn main() -> Result<(), sofi::build::BuildError> {
    sofi::build::sync_used_bundle_axum()
}
```

```rust
// src/main.rs
use std::borrow::Cow;
use axum::{Router, extract::Query, routing::get};
use serde::Deserialize;

sofi::ui!(htmx);
use ui::prelude::*;

mod kit {
    use super::*;

    #[derive(Props)]
    pub struct CardProps<'a> {
        pub title: Cow<'a, str>,
        pub highlighted: bool,
        pub class: Option<&'a str>,
        pub attrs: Attrs,
        pub children: Markup,
    }

    #[component]
    pub fn card(props: CardProps<'_>) -> Markup {
        // `try_apply` merges caller `class`/`style` onto `.card`; use `apply` when no root conflict is possible.
        props.attrs.try_apply(html! {
            section.card.is-highlighted[props.highlighted] class=[props.class] {
                h2 { (props.title) }
                (props.children)
            }
        }).expect("valid card root")
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Search {
    q: String,
}

fn render_rows(query: &str) -> Markup {
    let items = ["Coastal bird guide", "Spring bird counts", "Monthly rainfall"];
    let q = query.trim().to_ascii_lowercase();
    html! {
        ul {
            @for item in items.into_iter().filter(|i| q.is_empty() || i.to_ascii_lowercase().contains(&q)) {
                li { (sofi::components::SlotText::new(item)) }
            }
        }
    }
}

async fn page(Query(search): Query<Search>) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                (ui::bundle_head_markup())
                (ui::scripts_markup())
            }
            body {
                kit-card title=(Cow::Borrowed("Documents")) highlighted data-testid="search-card" {
                    form role="search" action="/" method="get"
                        hx-get="/results"
                        hx-trigger="input delay:250ms, submit"
                        hx-sync="this:replace"
                        hx-target="#results"
                        hx-swap="innerHTML" {
                            input type="search" name="q" value=(search.q) placeholder="Filter documents…";
                            sl-button variant=(ui::SlButtonVariant::Primary) { "Search" }
                        }
                    div id="results" aria-live="polite" { (render_rows(&search.q)) }
                }
            }
        }
    }
}

async fn results(Query(search): Query<Search>) -> Markup {
    render_rows(&search.q)
}

fn app() -> Router {
    Router::new()
        .route("/", get(page))
        .route("/results", get(results))
        .merge(ui::assets_router())
}
```

## Key differences React devs notice immediately

1. **Props and attributes are checked at compile time.**
   - Omitting `title` on `kit-card` or passing `size="huge"` to `sl-button` is a compile error, just like TypeScript—except `hx-target`, `hx-swap`, `hx-trigger`, and `hx-sync` are checked at compile time too.
   - Use `#[prop(into)]` on `Cow<'a, str>` or `String` fields when you want callers to write `title="Documents"` directly without `Cow::Borrowed(...)`.
2. **Real browser events & Web Components instead of synthetic React wrappers.**
   - npm packages in `[package.metadata.sofi.dependencies]` are parsed from `custom-elements.json` and `.d.ts` into typed Rust builders and enum variants (like `ui::SlButtonVariant::Primary`).
   - `sync_used_bundle_axum()` traces only the Web Components your Rust templates actually use, tree-shakes their ESM graph with Oxc, pre-compresses `.gz` assets, and serves them from `ui::assets_router()`.
3. **Live streaming without manual `EventSource` boilerplate.**
   - For server-pushed updates, add `hx-ext="sse"` on an element and format multi-line HTML fragments with `sofi::sse::event("row", &markup)`.
   - For hot lists with zero intermediate allocations, stream directly into Maud's buffer using `sofi::prelude::render_fn(|buf| ...)` or `sofi::components::SlotText::new(...)`.
4. **Zero-config debug reload.**
   - In debug builds (`cargo watch -x run` or `bacon run`), `ui::bundle_head_markup()` and `ui::assets_router()` automatically wire `/__sofi_reload` to refresh the browser when the server restarts. In `--release`, it compiles out completely.

## Where to go next

- [Axum + Maud + HTMX drop-in playbook](axum-maud-htmx.md) — incremental adoption from zero `build.rs` to Docker offline builds.
- [Backends, typed templates, and local components](backends.md) — full `#[derive(Props)]`, `#[component]`, `Attrs`, and strict `htmx` rules.
- [Bundle and serve assets through Cargo and Axum](cargo-bundle.md) — caching, budgets, `cli_build`, and `/__sofi_reload`.
- [Styling with CSS tokens and themes](styling.md) — generated `ui::tokens::*`, `ui::Theme`, and `style={ ... }`.
