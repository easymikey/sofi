# Add Sofi to an existing Maud app

Start with one fragment. Keep the existing layout, router, styles and asset
pipeline. Local components and HTMX attribute checks need no Sofi CLI,
manifest or build script.

## 1. Match the Maud version

Run `cargo tree -i maud` in the application. Keep the existing `maud` entry,
including features such as `axum`. Add **one** of these lines to `[dependencies]`.

**Maud 0.27**

```toml
sofi = { version = "0.8", default-features = false, features = ["htmx"] }
```

**Maud 0.28**

```toml
sofi = { version = "0.8", default-features = false, features = ["maud-0-28"] }
```

The 0.28 feature includes HTMX checks. If Cargo reports two versions of
Maud, use `cargo tree -d` to find the dependency selecting the other version.
If you also use Sofi in `[build-dependencies]`, match its Maud features to
the runtime dependency.

## 2. Keep the layout, move one button

This is a complete module. `page` still uses Maud. The new `controls` module
uses Sofi's `html!` and returns a value the layout already knows how to render.

```rust
use maud::html;

mod controls {
    use sofi::prelude::*;

    pub fn status(label: &str) -> Html {
        html! { htmx;
            a id="status" href="/status" hx-get="/status"
                hx-target="this" hx-swap="outerHTML" {
                (label)
            }
        }
    }
}

pub fn page() -> sofi::Html {
    html! {
        main {
            h1 { "Dashboard" }
            (controls::status("Refresh status"))
        }
    }
}
```

The return type `sofi::Html` is Maud's `Markup` on 0.27 and `Html` on 0.28.
Keep the existing return type if you prefer.

If both functions live in the same module, leave `use maud::html` in place
and spell the new macro `sofi::html!`. Avoid importing two macros named
`html` into one scope. You can also embed an existing Maud fragment inside a
Sofi template with `(existing_view())`.

## 3. Check both request paths

Run `cargo check`. Changing `outerHTML` to `outerHtml` should produce a
compile-time diagnostic in the checked template. Restore the valid spelling.

Sofi checks attributes; the browser still needs HTMX. Keep your existing
script if it is already loaded. For `GET /status`, return
`controls::status("Online")` to HTMX and a full page to a normal visit.
Click twice to check that the replacement still has its target and attributes.
With JavaScript disabled, `href` should take you to the full page.

The [runnable example](../../examples/partial-rendering/) shows a Maud layout
and a Sofi form sharing one Axum handler. See the [response guide](../../examples/partial-rendering/guide.md)
for caching, history and out-of-band updates. Add [generated bindings](cargo-bundle.md)
only if you need a component manifest or a bundled asset pipeline.
