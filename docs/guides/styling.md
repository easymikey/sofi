# CSS tokens and themes

Put theme values in a stylesheet and list it in the package's `assets`.
Switch themes by applying a class to a parent. Use `style={ ... }` for
individual declarations that belong to a specific instance.

```css
:root { --action-color: #1e40af; }
.night { --action-color: #93c5fd; }
x-button { color: var(--action-color); }
```

```rust
html! { x-button style={ padding: "8px"; opacity: 0.8; } { "Save" } }
```

List CSS files in `tokens` to generate `var(...)` references in Rust. Forward
inline styles with `attrs=(props.attrs)` on the receiving native or custom element.
Maud escapes HTML; only interpolate trusted CSS. See [asset delivery](cargo-bundle.md).
