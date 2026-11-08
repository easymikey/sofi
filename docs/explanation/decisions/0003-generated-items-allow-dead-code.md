# 0003: Generated items allow dead code themselves

- Status: accepted
- Date: 2026-11-09

## Context

A binary crate that includes a generated file and uses only some elements got `dead_code` warnings for never-used variants, methods, `Slot` and `script_tags`, so every user wrote `mod x { #![allow(dead_code)] include!(..) }`. A library crate does not see them because its items are `pub` and reachable. `include!` cannot carry an inner attribute, so the generated file cannot silence the lint for itself as a whole.

## Options

- One attribute per top-level item: `#[allow(dead_code, reason = ...)]` on each item (an `allow` on a `mod` or `impl` covers what it holds). Costs one line per item in every generated file.
- A wrapper module the user names, with the items emitted inside it: one inner attribute, but it needs a new option, changes the paths of every item, and still cannot be `include!`d with an inner attribute.
- Documentation only (the readme advice): free, and every user pays it.

## Decision

The core emitter adds `#[allow(dead_code, clippy::allow_attributes, reason = "a crate may use only some of the elements")]` to every top-level item in `emit::file`, the one place all backends (html, maud, leptos, dioxus) pass through; `mod components` and the impls of `__sofi_globals!` are covered by their parent or carry it in the macro. Macro invocations are skipped, since an attribute on them is itself an unused attribute. It wins over the wrapper because it needs no option, keeps paths as they are and works with `include!` and the features layout. `clippy::allow_attributes` is allowed alongside because the workspace-style lint would otherwise flag the generated `allow`, and `expect` would fail where the item is used.

Generated enums (`Tag`, the per-element `*Event` enums) get the same attribute with `clippy::enum_variant_names` added, in the same `emit::file` pass and not per backend: their variants are the manifest's tag and event names (`Tag::SlDialog`, `SlDialogEvent::SlShow`), which share a prefix by design, and a user crate under `cargo clippy -- -D warnings` would otherwise fail. The names stay as the manifest has them; the lint is allowed on emit. Other items keep only the `dead_code` allow.

## Consequences

Binary crates need no `allow` of their own, and the readme advice is gone. Generated files grow by one attribute per item. The reason is the same text everywhere, so one change updates it. Ports whose items pass through `emit::file` need nothing; a port that emitted top-level items outside it would have to add the attribute itself.
