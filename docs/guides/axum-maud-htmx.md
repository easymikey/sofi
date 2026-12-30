# Serve Maud fragments with Axum and HTMX

Run the [Lit + HTMX example](../../examples/lit-htmx/) with `sofi fetch` and
`cargo run --locked` from its directory. Open `http://127.0.0.1:3000/`.
Click **Add card** to request a fragment, then close a card to remove it.

## Wire the page

Enable Maud's `axum` feature for response conversion and the
[Axum build](cargo-bundle.md) for embedded assets. For strict checks use
Sofi's `htmx` on Maud 0.27 or `maud-0-28` without defaults on 0.28.
Include the HTMX browser script as a package dependency.

```rust
sofi::slay!();
use slay::*;

async fn page() -> Markup {
    html! {
        (DOCTYPE)
        html {
            head { (slay::head()) (slay::scripts()) }
            body {
                button hx-post="/cards" hx-target="#cards" hx-swap="beforeend" { "Add" }
                div id="cards" {}
            }
        }
    }
}
```

Register `get(page)` at `/`, `post(add_card)` at `/cards` and merge
`slay::router()` into the router. Return only the new card from `add_card`:
`beforeend` appends the response inside `#cards`. Keep scripts in the full page.

For replacements, multiple targets and history restoration, see
[Partial rendering](../../examples/partial-rendering/guide.md). The [tea calculator](../../examples/partial-rendering/)
uses one view for both a full page and a fragment.

## Pass data

For a custom element that sends its own request, set `name` and expose a `value` property. The bundle skips disabled controls, preserves arrays and leaves existing form parameters intact.

Use `hx-trigger` for browser events and `sse-swap` for events sent by the server.
The server can reuse a fragment returned by `html_lazy!` in a page and an SSE response.
See the [Maud example](../../examples/maud-028/).

For initial JSON, splice
`(json_script(Some("settings"), json))` into the page with an already serialized
JSON string. Read the element's `textContent` and parse it with `JSON.parse`.
The helper escapes HTML-sensitive characters without changing the JSON value.
See [template checks](backends.md) for events, selectors and forwarded attributes.
