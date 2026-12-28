# Styling components with CSS tokens and themes

In the [starter project](../getting-started.md), `kit/theme.css` is listed in `assets`. Edit the custom property values in that file, for example:

```css
.theme-day { --starter__notice-color: #1e40af; }
.theme-night { --starter__notice-color: #93c5fd; }

starter-notice { color: var(--starter__notice-color); }
```

With styling moved to CSS, `notice()` needs neither `style` nor `format!`:

```rust
html! { starter-notice { "Hello from Axum!" } }
```

Restart `cargo run` and request the notice again. To verify the night theme, swap `theme-day` for `theme-night` on `<html>` in browser developer tools.

When you need a CSS variable reference in Rust, Sofi generates a `&str` [token](cargo-bundle.md#tokens-and-css-themes) `ui::tokens::NOTICE_COLOR` whose value is `"var(--starter__notice-color)"`, not a hardcoded theme color.

## Inline element styles

Import `crate::ui::prelude::*` (or `sofi::prelude::*`) and write declarations inside a `style={ ... }` block:

```rust
html! {
    starter-notice style={ color: crate::ui::tokens::NOTICE_COLOR; padding: "8px"; opacity: 0.8; } {
        "Notice"
    }
}
```

A `style={ ... }` block requires at least one declaration. Property names are written directly in the template (`background-color`, `--notice-gap`), and values are any Rust expression implementing `Display`, such as `gap()`. Expressions evaluate once in source order, require a trailing `;`, and keep whatever CSS units you provide.

Inline `style={ ... }` works in `html!` with either prelude (`sofi::prelude::*` or `crate::ui::prelude::*`) on native HTML elements and forwards to local components via `Attrs`. If the local component's root element already has `style` or `class`, call `attrs.try_apply(root)` to merge them (`attrs.apply(root)` inserts attributes directly).

Plain string attributes (`style="color:red"` and `style=(css)`) remain valid. Sofi escapes HTML, not CSS syntax or untrusted values; pass only trusted CSS values.

During Cargo builds, the [CSS budget](cargo-bundle.md#bundle-size-budgets) measures raw stylesheet bytes before HTTP compression. `minify_css = true` requires `lightningcss` on `PATH` and applies only to `sofi sync --bundle` and `sofi vendor --bundle`, where the limit is checked after minification.
