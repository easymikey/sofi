# Partial rendering with Sofi and HTMX

When the serving count changes, the recipe changes with it. The heading,
brewing instructions and scripts can stay where they are. Render the recipe
once and use the same Rust function on the initial page and on each click.

Run the [tea calculator](README.md) and open the Network panel.
Click **+**. The response starts with `<form id="recipe"`, not `<!DOCTYPE html>`.
Open the request URL in a new tab to see the same result as a full page.

## Pick a target that owns the changing state

Here is the essential part of [the view](src/main.rs):

```rust
use sofi::prelude::*;

fn recipe(cups: u16) -> Html {
    html! { htmx;
        form id="recipe" method="get" action="/" hx-get="/"
            hx-target="this" hx-swap="outerHTML" {
            input type="hidden" name="cups" value=(cups);
            button name="msg" value="less" disabled[cups == 1] { "Less" }
            span { (cups) " cups" }
            button name="msg" value="more" disabled[cups == 8] { "More" }
        }
    }
}
```

The form owns the count **and** the disabled buttons. Replacing just the
number would leave the next request using the old count. `outerHTML` replaces
the form itself, so the response must include the form and its HTMX attributes.
Keep the live region outside the form so it survives the swap.

With `sofi::prelude::*`, `htmx;` enables [attribute checks](../../docs/guides/backends.md#strict-htmx-attribute-checking).
Check actual target selection in a browser. Use `hx-select` to extract a
fragment from an existing full-page endpoint; it saves no server work or bytes.

## Choose the response in Axum

```rust
use axum::http::HeaderMap;

fn wants_fragment(headers: &HeaderMap) -> bool {
    headers.get("HX-Request").is_some_and(|v| v == "true")
        && !headers.contains_key("HX-History-Restore-Request")
}
```

Use the result **before** loading data needed only for the page shell.
If multiple controls call the same URL, check `HX-Target` against known IDs.
These headers control presentation only. Authenticate and authorize every
request, and protect writes against CSRF.

| Intent | Target and swap | Return |
| --- | --- | --- |
| Replace one row | `closest tr`, `outerHTML` | A complete `<tr>` |
| Refresh search results | `#results`, `innerHTML` | Children of `#results` |
| Append a page | `#results`, `beforeend` | Only new entries |
| Remove a row | `closest tr`, `outerHTML` | `200 OK` with an empty body |
| Leave the DOM alone | Any | `204 No Content` |

For a write, return the fragment directly after success. A normal form can
instead receive a `303 See Other` to a GET page. HTMX 2 skips swaps for 4xx
responses by default: configure response handling if a validation error must
replace a form. Test the failure path as well as a successful submission.

## Update two places in one response

Suppose a POST adds a book. Target `#favorites` with `outerHTML` and return
the list plus a sibling for the counter in the header:

```rust
fn favorites(titles: &[&str]) -> Html {
    html! { htmx;
        ul id="favorites" {
            @for title in titles { li { (title) } }
        }
        span id="favorite-count" hx-swap-oob="true" { (titles.len()) }
    }
}
```

HTMX replaces the existing `#favorite-count` by ID, then swaps the list into
the main target. Keep the counter outside that target. If the response already
contains both elements without OOB attributes, put `hx-select="#favorites"`
and `hx-select-oob="#favorite-count"` on the requesting form instead.

## Keep search input and history intact

```rust
fn search() -> Html {
    html! { htmx;
        form action="/books" method="get" hx-get="/books"
            hx-trigger="input changed delay:250ms, submit"
            hx-target="#results" hx-sync="this:replace" hx-replace-url="true" {
            input type="search" name="q" aria-label="Search books";
        }
        div id="results" {}
    }
}
```

The input stays focused because the response replaces only the results.
`this:replace` supersedes an older search; cancelling a request does not undo
a database write. For explicit navigation use `hx-push-url` instead of
replacing the current history entry.

On a history cache miss return a full page, even if `HX-Request` is present.
When a URL serves multiple representations, append `HX-Request` and
`HX-History-Restore-Request` to `Vary` on **both** responses. Include
`HX-Target` if it affects the result. Preserve existing values such as
`Accept-Encoding`.

For sensitive responses, use `Cache-Control: no-store`. HTMX history snapshots
are separate: add `hx-history="false"` while a one-time secret is visible,
and never return the secret again on a GET or history restore.
