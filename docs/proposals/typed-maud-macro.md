# Typed custom elements in Maud templates

**Implemented on this branch, not released.** A template selects one generated kit. Native elements remain Maud markup. Hyphenated elements in markup position must exist in the kit; Sofi lowers them to generated builders, then delegates rendering and escaping to Maud.

## Install in the consuming crate

Enable `maud-macro` on **both** the build dependency that generates the bindings and the normal dependency that expands templates. Keep `maud = "0.27"` as a normal dependency named `maud`: upstream Maud's macro emits `extern crate maud`. Sofi itself can be renamed (use the same Cargo alias in both tables). Until release, point both Sofi entries at this checkout:

```toml
[dependencies]
kitgen = { package = "sofi", path = "../sofi/crates/sofi", default-features = false, features = ["maud-macro"] }
maud = "0.27"

[build-dependencies]
kitgen = { package = "sofi", path = "../sofi/crates/sofi", features = ["maud-macro"] }
```

In `build.rs`, use `kitgen::maud::build("vendor/ui/custom-elements.json")`. For a custom plan, select `kitgen::Elements::<kitgen::maud::TypedMaud>::new(...)` and `Codegen::file`. Plain `Maud` remains the builder-only generator. Cargo's `sync_used_bundle` selects typed bindings for a Maud library when built with the feature; the shared bundle head is not itself a kit.

```rust
mod ui {
    include!(concat!(env!("OUT_DIR"), "/elements.rs"));
    kitgen::bind_maud!(crate::ui);
}

fn search(title: &str, busy: bool) -> maud::Markup {
    ui::html! {
        form {
            ui-input name="query" value=(title) hx-get="/search" hx-trigger="input"
                hx-target="#results" {}
            ui-button disabled=[busy] { "Search" }
            div #results {}
        }
    }
}
```

`bind_maud!` installs an `html!` visible **within the consuming crate**, without exporting anything at its root. The module path is explicit because `include!` can appear in an arbitrarily nested module. Alternatively use `kitgen::maud_html!(crate::ui; ui-button { "Save" })` without the binding. Multiple kits may each have their own wrapper. To mix kits in one template, splice the other kit's template: `(other::html! { other-card {} })`. Cross-crate consumers of a bindings library should call its public rendering functions; the private schema is not an exported macro API. For Cargo-bundled bindings, place the wrapper in a facade module pointing at the generated **library**, for example `mod ui { kitgen::bind_maud!(crate::bindings::lib_acme_kit); }` after including the shared `bindings` module.

## What gets checked

| Syntax on a component | Contract |
| --- | --- |
| `ui-button` | Looks up the **emitted HTML tag**, including renames. The generated schema records allocated Rust type and setter names; no guessed PascalCase or snake_case lookup. |
| `name="q"`, `value=(title)` | Looks up the original manifest attribute. Rust checks the expression against the generated setter signature. A closed union may require an enum expression such as `variant=(ui::UiButtonVariant::Primary)`; a string is not automatically converted to an enum. |
| `disabled`, `disabled=[flag]` | Passes `true` or a boolean expression to the setter. For a boolean HTML flag, false omits the attribute. Native Maud's optional-attribute syntax is unchanged on native elements. |
| `#results`, `.a.b` | Static ID or contiguous class list. For dynamic values use `id=(expr)` or `class=(expr)`. |
| `id`, `class`, `role`, `slot`, `style`, `hx-*`, `data-*`, `aria-*`, `on` followed by lowercase ASCII letters | Raw `.attr(name, value)` takes precedence over a schema setter. Values are escaped for HTML, **not** validated as URLs, JavaScript, CSS, or HTMX. Never use untrusted event-handler text. |
| `;`, `{}`, `{ span { "Save" } }` | Empty means no children call; otherwise recursively render the body and pass it to the builder's `children` setter. Rust rejects children if that builder has no such setter. |

Unknown tags/typed attributes are macro errors. Invalid values are Rust type errors; checks are only as strong as the generated signature for that manifest. Native attributes have no additional Sofi validation. `@let`, Rust conditions, loop and match patterns/guards, and parenthesized splices are Rust, not markup. Control-flow bodies are markup. Native attribute values, their toggles, shorthand, and escaping stay with upstream Maud.

## Limits and verification

- This is server-rendered markup, not typed DOM handles, JS properties, method calls or event listeners. Use component-specific builder helpers (e.g. named-slot helpers), Rust splices, or the client API when needed. Unbound custom elements can be explicitly spliced from `maud::html!`. Custom attributes accept literal or parenthesized Rust values, not the entire native Maud attribute grammar. Literal tag/attribute names must be representable by Maud tokens; arbitrary strings are not tag expressions.
- `tests/typed-maud` is a Cargo consumer with **renamed Sofi**, multiple generated kits, a renamed tag and reserved setter names. Its build script enumerates every `tagName` declaration in the pinned Shoelace 2.20.1 manifest and generates a markup-only template per tag. For each, the default workspace consumer test compares its render with the real public builder rendered through ordinary Maud, and checks the expected literal start/end tags: **58 distinct tags, 58 rendered, none missing or unsupported**. This verifies base rendering, not every prop, interaction, slot, or browser registration. Other tests compare nested native/custom markup and control flow with ordinary Maud/builders; compile-fail cases cover a typo in a tag, a typo in an attribute, and a string passed to a closed union.
- Cargo's used-bundle scan recognizes literal tags in template source, including fragment-only `.rs` files under `src` and nested kit templates inside Rust splices. Invocation discovery matches Rust tokens, not mentions in comments or strings. It searches ordinary Rust groups and macro arguments for explicit template calls (for example `vec![ui::html! { x-card {} }]`), without treating the surrounding tokens as markup. It skips `stringify!` arguments and `macro_rules!` definitions. It does not expand macros, infer dynamically constructed tags, or scan sources generated into `OUT_DIR`. Quoted literal tag names remain a separate explicit selection signal. Scanner selection/warnings are separate from macro validation.
- Each template expansion consumes the kit’s name table; compile-time overhead for very large kits or template counts has not been benchmarked. No Maud fork, editor completion guarantee, browser interaction test, or change to other backends. Run `cargo test -p sofi-typed-maud-tests --features used-bundle --locked` to reproduce the consumer and mixed-kit JS registration checks. Both run in the full workspace check.
