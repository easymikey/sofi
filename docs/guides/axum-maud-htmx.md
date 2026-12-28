# Axum + Maud + HTMX Drop-In Playbook

Add Sofi to an existing Axum, Maud, and HTMX service in three incremental steps—starting with zero `build.rs` and zero Node.js, then adding Web Component bundling, and finally wiring production patterns.

## What you get out of the box

| Capability | What Sofi provides |
| --- | --- |
| Typed local components | `#[derive(Props)]`, `#[component]`, `kit-*` / `*-kit-*` / `*-ui-*` tags, `Attrs` forwarding, and `Cow<'a, str>` props |
| Compile-time HTMX checks | Validation for `hx-swap`, `hx-target`, `hx-trigger`, `hx-boost`, `hx-sync`, `hx-*` typos, and optional `data-*` allowlists |
| Typed Web Components | Rust builders and enum attributes generated from `custom-elements.json` and `.d.ts` with `rust-analyzer` completions |
| Zero-Node asset bundling | Tree-shaken ESM JS and CSS via Oxc in `build.rs`, delivered in memory by `ui::assets_router()` |
| Production HTTP caching | Build-time `.gz` pre-compression, `ETag`/`304`, `immutable` cache headers for hashed assets, and debug SSE live-reload |
| Tokens, themes, & budgets | Generated `ui::tokens::*`, `ui::Theme`, inline `style={ ... }`, `sofi.lock` `sha512` pins, `SOFI_REGISTRY_TOKEN`, and JS/CSS budgets |

---

## Step 1: 60-second drop-in (zero `build.rs`, zero npm)

Start with Sofi's proc-macro layer only. No `build.rs`, no CLI, and no npm packages are required.

### 1. Add `sofi` to `Cargo.toml`

```toml
[dependencies]
axum = "0.8"
maud = { version = "0.27", features = ["axum"] }
sofi = { version = "0.8", features = ["htmx"] }
```

### 2. Swap the prelude and keep migrating incrementally

Replace `use maud::html;` with `use sofi::prelude::*;` in modules you want checked. `sofi::prelude::*` re-exports `html!`, `Markup`, `Render`, `DOCTYPE`, `PreEscaped`, `Props`, `component`, `Attrs`, and `render_fn` (plus `HxSwap`, `HxTriggers`, and `hx_swap!` with the `htmx` feature). Any unmigrated handler can keep calling `maud::html!` directly without conflict.

```rust
use std::borrow::Cow;
use sofi::prelude::*;

pub mod app_kit {
    use super::*;

    #[derive(Props)]
    pub struct RowCardProps<'a> {
        pub title: Cow<'a, str>,
        #[prop(default = 20)]
        pub limit: u16,
        pub selected: bool,
        pub class: Option<&'a str>,
        pub attrs: Attrs,
        pub children: Markup,
    }

    #[component]
    pub fn row_card(props: RowCardProps<'_>) -> Markup {
        props.attrs.apply(html! {
            article class=[props.class] data-limit=(props.limit) data-selected[props.selected] {
                h3 { (props.title) }
                (props.children)
            }
        })
    }
}
```

Use `props.attrs.apply(...)` to forward `hx-*`, `data-*`, `aria-*`, and `style` onto the root element (if the root element already sets `class` or `style` and you want to merge them, call `props.attrs.try_apply(...)` and handle `sofi::components::ApplyError`).

Sofi resolves local components in caller scope across three tag families:

| Tag in `html!` | Resolved Rust path |
| --- | --- |
| `kit-badge` | `kit::Badge` |
| `app-kit-row-card` | `app_kit::RowCard` |
| `billing-ui-plan` | `billing_ui::Plan` |

### 3. Enable compile-time HTMX validation

Put `htmx;` at the top of `html!` to turn on strict `hx-*` checks for that template (in Step 2, `sofi::ui!(htmx);` enables it crate-wide):

```rust
async fn rows() -> Markup {
    html! {
        htmx;
        app-kit-row-card
            title=(Cow::Borrowed("Invoices"))
            selected
            .highlight
            hx-get="/invoices/rows"
            hx-target="closest section"
            hx-trigger="revealed delay:150ms"
            hx-swap="outerHTML swap:100ms"
            hx-sync="this:replace" {
                "Loading…"
            }
    }
}
```

- Invalid `hx-swap`, `hx-target` (`closest` without selector), `hx-trigger` (`delay:soon`), `hx-sync` (`this:unknown`), `hx-boost`, and misspelled `hx-*` names fail at compile time with suggestions.
- For runtime `hx-swap` values, parse into `sofi::HxSwap` (or use compile-time `sofi::hx_swap!("innerHTML swap:100ms")`); for runtime triggers, use `sofi::HxTriggers` or `sofi::htmx::Attribute::Trigger.validate(input)?`.
- **Editor completions:** Inside `html!`, `rust-analyzer` completes native HTML attributes (`div cl` → `div class`), Rust keyword escapes (`button r#type="submit"`), and once Step 2 generates bindings, Web Component tags and attributes one hyphen-separated segment at a time (`sl-but` → `sl-button`, `sl-button va` → `sl-button variant`).

---

## Step 2: Web Components + zero-Node asset bundling

Add npm Web Components or browser scripts (such as Shoelace and `htmx.org`) directly in `Cargo.toml`—no `package.json`, `node_modules`, or Node.js required.

### 1. Configure `Cargo.toml` and `sofi.lock`

```toml
[dependencies]
axum = "0.8"
maud = { version = "0.27", features = ["axum"] }
sofi = { version = "0.8", features = ["htmx"] }

[build-dependencies]
sofi = { version = "0.8", default-features = false, features = ["axum", "maud"] }

[package.metadata.sofi]
registry = "https://registry.npmjs.org/"

[package.metadata.sofi.dependencies]
"@shoelace-style/shoelace" = "2.20.1"
"htmx.org" = "2.0.11"
```

> **Tip:** To keep Oxc and codegen crates out of your application's `Cargo.lock`, use `sofi = { version = "0.8", default-features = false }` in `[build-dependencies]`, add `backend = "maud"` under `[package.metadata.sofi.build]`, and call `sofi::cli_build::sync_out_dir_axum(std::path::Path::new("."))` in `build.rs` with `sofi-cli` installed.

Resolve and pin transitive `sha512` checksums into `sofi.lock` beside `Cargo.toml` (requires `sofi-cli`):

```sh
cargo binstall sofi-cli
sofi update --config Cargo.toml
```

Commit both `Cargo.toml` and `sofi.lock`. During online `cargo build` or `cargo run`, `build.rs` auto-fetches any missing pins from `sofi.lock` when `sofi-cli` is installed.

### 2. Add a 3-line `build.rs`

```rust
fn main() -> Result<(), sofi::build::BuildError> {
    sofi::build::sync_used_bundle_axum()
}
```

Sofi scans your Rust sources (`src/` and `templates/` by default), traces only the Web Components your templates use (including HTMX fragment handlers), tree-shakes their ESM graph, minifies Lit CSS, and embeds everything into `OUT_DIR`.

### 3. Bind `ui`, render `<head>`, and merge `ui::assets_router()`

```rust
use axum::{Router, routing::{get, post}};

sofi::ui!(htmx);
use ui::prelude::*;

async fn page() -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                (ui::bundle_head_markup())
                (ui::scripts_markup())
            }
            body {
                sl-button variant=(ui::SlButtonVariant::Primary)
                    hx-post="/save"
                    hx-target="#status"
                    hx-swap="innerHTML" {
                        "Save"
                    }
                div id="status" {}
            }
        }
    }
}

async fn save() -> Markup {
    // Never include bundle_head_markup() or scripts_markup() in HTMX fragments.
    html! {
        sl-alert variant=(ui::SlAlertVariant::Success) open { "Saved" }
    }
}

fn app() -> Router {
    Router::new()
        .route("/", get(page))
        .route("/save", post(save))
        .merge(ui::assets_router())
}
```

- `ui::prelude::*` re-exports `DOCTYPE`, `PreEscaped`, `Render`, `Markup`, `Attrs`, `Props`, `component`, and all generated kit builders—no separate `use maud::DOCTYPE;` import is needed.
- `(ui::bundle_head_markup())` emits stylesheet `<link>` tags and the single `<script type="module">` bundle.
- `(ui::scripts_markup())` emits `<script defer src="...">` for plain scripts inferred from `package.json` (like `htmx.min.js`).
- Place both once in `<head>`—never repeat them in HTMX fragment responses.
- `.merge(ui::assets_router())` serves all assets from binary memory with:
  - Build-time `.gz` pre-compression (`Content-Encoding: gzip` + `Vary: Accept-Encoding`).
  - SHA-256 `ETag` with conditional `304 Not Modified`.
  - `Cache-Control: public, max-age=31536000, immutable` on hashed JS bundles and fingerprinted CSS.
  - Debug-only SSE live-reload at `/__sofi_reload` (`#[cfg(debug_assertions)]`, compiled out in `--release`).

#### Custom local prefix and module path (`local = "app" => crate::components`)

By default, local components use `kit-*`, `*-kit-*`, or `*-ui-*` prefixes resolved in the caller's scope. Pass `local = "<prefix>" => <path>` to `sofi::ui!` (or `sofi::bind_maud!`) to resolve `<prefix>-*` tags directly under an explicit module path with no per-file component imports and no `kit` module:

```rust
sofi::ui!(htmx, local = "app" => crate::components);
// In a shared workspace UI crate:
// sofi::ui!(pub htmx, local = "app" => crate::views::kit);
```

With that binding, `app-search-bar query="sofi";` in any template resolves directly to `crate::components::SearchBar` (and takes priority over `*-ui-*` if the prefix ends with `-ui`). Omit `=> <path>` (`local = "app"`) to resolve `<prefix>-*` components in the template's current Rust scope instead.

---

## Step 3: Production patterns

### Zero-allocation buffer streaming (`render_fn` and `SlotText`)

When rendering large lists, custom HTML fragments, or slotted text, stream directly into Maud's output `String` instead of allocating an intermediate `Markup` per item:

```rust
use std::borrow::Cow;
use sofi::components::{SlotText, render_fn};
use sofi::prelude::*;

fn rows_fragment<'a>(items: &'a [(u64, Cow<'a, str>)]) -> Markup {
    html! {
        ul {
            @for (id, label) in items {
                li {
                    (render_fn(|buf| {
                        use std::fmt::Write as _;
                        let _ = write!(buf, "<span data-id=\"{id}\">");
                    }))
                    (SlotText::new(label.as_ref()))
                    (PreEscaped("</span>"))
                }
            }
        }
    }
}
```

- `render_fn(|buf| ...)` (re-exported in `sofi::prelude` and `sofi::components`) returns `impl Render` that appends raw HTML straight into Maud's buffer.
- `SlotText<'a>` (`sofi::components::SlotText`) accepts `&'a str`, `String`, or `Cow<'a, str>` and writes HTML-escaped text straight into Maud's buffer with no intermediate `Markup` allocation.

### Multi-line HTMX SSE framing (`sofi::sse::event`)

Server-Sent Events require every line of a multi-line HTML fragment to carry its own `data: ` prefix, followed by a blank line (`\n\n`). Use `sofi::sse::event(name, &markup)` to frame any `Markup` (including pretty-printed or multi-element fragments) for HTMX's `sse` extension:

```rust
use std::convert::Infallible;
use axum::{body::Body, http::header, response::IntoResponse};
use sofi::prelude::*;

fn sse_page() -> Markup {
    html! {
        div hx-ext="sse" sse-connect="/events" {
            tbody id="rows" sse-swap="row" hx-swap="beforeend" {}
        }
    }
}

async fn events() -> impl IntoResponse {
    let row = html! {
        tr {
            td { "INV-1042" }
            td { "Paid" }
        }
    };
    let frame = sofi::sse::event("row", &row);
    let stream = futures_util::stream::once(async move { Ok::<_, Infallible>(frame) });
    ([(header::CONTENT_TYPE, "text/event-stream")], Body::from_stream(stream))
}
```

`sofi::sse::event("row", &row)` strips `\r`/`\n` from the event name, splits `row` across `data: ...` lines (emitting an empty `data: ` line when the markup is empty), and terminates the frame with `\n\n`.

### CSS tokens and themes

Custom properties declared in bundled or `tokens` stylesheets (for example `--kit__notice-color: #1e40af;` in `theme.css`) generate `ui::tokens::*` `&str` constants holding `"var(--kit__notice-color)"`. Theme classes (`.theme-day`, `.theme-night`, `.theme-ocean`) generate `ui::Theme`:

```rust
html! {
    html lang="en" class=(ui::Theme::Day.as_str()) {
        head { (ui::bundle_head_markup()) (ui::scripts_markup()) }
        body {
            p style={ color: ui::tokens::NOTICE_COLOR; padding: "8px"; } {
                "Themed notice"
            }
        }
    }
}
```

### Shared workspace UI crate

In a multi-crate workspace, put `[package.metadata.sofi]`, `sofi.lock`, and `build.rs` in your shared `ui` crate (`crates/ui`), expose `pub mod ui` from `crates/ui/src/lib.rs`:

```rust
// crates/ui/src/lib.rs
sofi::ui!(pub htmx);
```

And configure `scan` in `crates/ui/Cargo.toml` so templates in sibling crates are traced into the bundle:

```toml
[package.metadata.sofi.vendor]
scan = ["src", "../app/src"]
```

Your Axum app crate imports `use my_ui::ui::prelude::*;`, renders `(my_ui::ui::bundle_head_markup())` and `(my_ui::ui::scripts_markup())`, and mounts `.merge(my_ui::ui::assets_router())`.

### JS and CSS size budgets

Fail the build before emitting oversized bundles by adding byte limits in `Cargo.toml`:

```toml
[package.metadata.sofi.build.budget]
js = "75 KB"
css = "55 KB"
total = "120 KB"
```

### Private npm registries

Route private scopes in `Cargo.toml` and pass credentials via environment variables (bound strictly to that registry's host, port, and path prefix):

```toml
[package.metadata.sofi]
registry = "https://registry.npmjs.org/"

[package.metadata.sofi.registries.internal]
url = "https://npm.example.com/repository/npm-private/"
scopes = ["@internal"]
```

```sh
# Default registry:
export SOFI_REGISTRY_TOKEN="npm_..."
# Named [package.metadata.sofi.registries.<name>] (uppercased, '-' -> '_'):
export SOFI_REGISTRIES_INTERNAL_TOKEN="..."
```

Basic auth is also supported via `SOFI_REGISTRY_AUTH` / `SOFI_REGISTRIES_<NAME>_AUTH` (`user:password` or Base64).

### Multi-stage `Dockerfile` (offline release build)

Pre-populate Sofi's cache with `sofi fetch` in the builder stage so `cargo build --release --locked --offline` runs with zero network access and the runtime image needs only the single Rust binary:

```dockerfile
# syntax=docker/dockerfile:1
FROM rust:1.96-slim AS builder
WORKDIR /app

RUN cargo install cargo-binstall --locked \
    && cargo binstall -y sofi-cli

COPY Cargo.toml Cargo.lock sofi.lock ./
COPY crates ./crates
COPY src ./src

# Populate ~/.cache/sofi from sofi.lock (mount token if using a private registry)
RUN --mount=type=secret,id=npm_token,env=SOFI_REGISTRY_TOKEN \
    sofi fetch --config Cargo.toml

# Build fully offline with embedded .gz assets compiled into the binary
RUN SOFI_OFFLINE=1 cargo build --release --locked --offline

FROM gcr.io/distroless/cc-debian12 AS runtime
COPY --from=builder /app/target/release/my-app /usr/local/bin/my-app
ENTRYPOINT ["/usr/local/bin/my-app"]
```

## Next steps

- [Configure `Cargo.toml` and `sofi.lock`](cargo-toml.md) — full metadata and lockfile reference.
- [Bundle and serve assets through Cargo and Axum](cargo-bundle.md) — `cli_build` vs. embedded `build`, caching, and SSE reload details.
- [Backends, typed templates, and local components](backends.md) — full `#[component]`, `#[derive(Props)]`, and `htmx` validation reference.
- [Styling with CSS tokens and themes](styling.md) — custom properties, theme classes, and `style={ ... }` blocks.
