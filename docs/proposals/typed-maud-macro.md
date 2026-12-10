# Proposal: typed custom elements in Maud templates

**Status: proposed, not implemented.** The feature and macro names below are design candidates, not an installation guide.

Maud accepts a literal `ui-input` tag without checking it against a Custom Elements Manifest. Sofi's generated builder checks the component-specific setters, but using it alongside ordinary HTML means switching syntax mid-template. Compare the builder splice:

```rust
maud::html! {
    div {
        (ui::UiInput::new().name("q").placeholder("Search")
            .attr("hx-get", "/search").attr("hx-trigger", "input changed delay:300ms")
            .attr("hx-target", "#results"))
        div #results {}
    }
}
```

with the proposed template:

```rust
ui::html! {
    div {
        ui-input name="q" placeholder="Search" hx-get="/search"
            hx-trigger="input changed delay:300ms" hx-target="#results" {}
        div #results {}
    }
}
```

## Proposed interface

An optional `maud-macro` feature on `sofi` would expose `sofi::maud_html!`. A generated Maud module would offer an `html!` wrapper that forwards the module path and template tokens. The direct form would let callers select a kit explicitly when several kits are in scope:

```rust
sofi::maud_html!(crate::ui; ui-button color=(ButtonColor::Brand) { "Save" })
```

## What the macro would check

Only hyphenated tags in **element position** would become builder splices. Native HTML, its attributes, and Maud directives would retain Maud's semantics; they would not gain Sofi schema checks. The rewrite would descend into markup bodies (including directive branches), not into Rust conditions, patterns, `@let` bindings, or `(expr)` splices. Upstream `maud::html!` would still render and escape the result.

| On a custom element | Proposed builder expression |
| --- | --- |
| `ui-input` | `crate::ui::UiInput::new()` |
| `name="q"`, `value=(title)` | `.name("q")`, `.value(title)` |
| `color=(ButtonColor::Brand)` | `.color(ButtonColor::Brand)` |
| `disabled`, `disabled=[flag]` | `.disabled(true)`, `.disabled(flag)` for a boolean setter |
| `hx-get="/search"` | `.attr("hx-get", "/search")`; likewise for `data-*`, `aria-*`, and proposed `on*` names |
| `#results` or `id="results"` | `.attr("id", "results")` |
| `.a.b` or `class="a b"` | `.attr("class", "a b")` |
| `slot`, `style`, `role` with a value | `.attr(name, value)` with the original attribute name |
| `{ "Save" }` or `{ span { "Save" } }` | `.children(maud::html! { … })` with nested custom elements rewritten first |
| `;` or `{}` | No children call |

Other component attributes would select snake_case typed setters, not silently fall back to `.attr()`. Raw passthrough attributes would receive no component-specific name or value validation. An unknown `ui-inpt` should fail at type lookup, `placholder` at method lookup, and `color="brand"` at type checking **if** the generated setter requires `ButtonColor`. The goal is to point at the offending tag, attribute, or value; exact diagnostics and rust-analyzer navigation/completion need experiments.

## Implementation questions

1. Prototype an optional `sofi-macros` proc-macro crate using `proc-macro2`, `quote`, and minimal `syn` features. Separate parsing (`parse.rs`) from lowering (`lower.rs`); expose `maud_html` in `lib.rs`. Test where a lightweight markup parser can distinguish markup from Rust in `@if`/`@else`, `@for`, `@match`, and `@let` without duplicating Maud's grammar.
2. Match generated tag and setter naming, including renames and collisions. Decide precedence when a manifest setter overlaps a passthrough name, how broad `on*` should be, and whether an unbound hyphenated tag needs an explicit escape hatch. Check boolean presence/omission against actual builder output rather than assuming bracket syntax is equivalent everywhere.
3. Gate the re-export in `crates/sofi` and wrapper generation in `crates/sofi/src/maud.rs`. Verify dependency paths in the consuming crate (including build-only dependencies and renamed crates). A plain `#[macro_export] macro_rules! html` exports at crate root: verify module-qualified access, hygiene, and collision-free wrappers for multiple generated kits before settling on that API.
4. Check `crates/sofi/src/used.rs` against the proposed syntax. Add a `--used` regression case for `ui::html! { ui-input {} }`; do not assume recognizing a builder path is enough.

## Verification before adoption

- In `tests/compile`, exercise native HTML around custom elements and native or custom children inside a builder. Compare rendered markup with explicit Maud/builder output, including escaping, empty bodies, IDs, classes, and `hx-get`, `hx-trigger`, `hx-target`, and `hx-swap-oob`.
- Cover control flow, Rust splices, dynamic `value=(title)`, and both values of `disabled=[flag]`. Compile a consumer with multiple generated kits and one with the feature disabled.
- Add compile-fail fixtures for an unknown tag, a misspelled typed attribute, and a string passed to an enum-only setter. Inspect spans and editor behavior separately from compiler acceptance.

Forking Maud or replacing its renderer is out of scope. The proposal does not change Askama, Leptos, Dioxus, or any other backend's template syntax.
