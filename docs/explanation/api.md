# The public API

The API of `sofi` keeps three roles apart. `Elements` says what to generate: a manifest path plus optional `only`, `except`, `rename` and `types` settings; the first three take typed `TagGlob` and `RenameRule` values, which a build script parses with `"sl-*".parse()?`. `Codegen` says where it goes: `Codegen::file`, `Codegen::modules` or `Codegen::features` place an `Elements` description. `run` and `write_to` are the effect: they read, generate and write; `output` only generates and returns the wanted files, which `reconcile` compares with a disk. Building an `Elements` or a `Codegen` reads nothing, so one `Codegen` serves all three, and every failure of every manifest arrives together from the call.

`Elements::generate` returns a `GeneratedModule` for one manifest. Its `Display` implementation produces the Rust source. `reconcile` returns an `OutputFilePlan` with the files to write, remove and keep. The supported surface includes `Codegen`, `Elements`, the backend modules and marker types, `TagGlob`, `RenameRule`, `ImportBase`, `Cache`, `Pins`, `CodegenOutput`, `Diagnostic`, `Input`, `Error`, `Errors`, `reconcile`, `OutputFilePlan` and the types their signatures name. Import these types from `sofi`; its `sofi-types` dependency is pinned to the exact release version. `Cache::package` returns `PackageDir`, so its read-only `path` and `exists` methods remain public. `RedactedUrl` names the credential-free URL text carried by `ParseError`.

Examples of types defined in `sofi-types` show the corresponding `sofi` import in prose. Their executable doctests use hidden imports from `sofi-types` to avoid a circular dependency on `sofi`.

`sofi::__private` contains implementation helpers and has no compatibility guarantee. Existing internal callers move helper imports there; `dir.store(unpack)` becomes `sofi::__private::store_package(&dir, unpack)`. Build scripts use `Codegen::run` or `Codegen::write_to` to write generated files.

## Construction rule

| Situation | Shape | Examples |
| --- | --- | --- |
| one required argument plus optional settings | a value with consuming `self -> Self` combinators, then a terminal call | `Elements::new(path).only(..).rename(..)`, `SlButton::new().variant(..)` |
| a choice among a few shapes, every part required | one constructor function per variant | `Codegen::file(path, elements)`, `Codegen::modules(dir, elements)`, `Codegen::features(dir, elements)` |
| values that combine | `Default` + `FromIterator<Self>` + `From<[Self; N]>`; no `Add` | `Codegen`, the generated children type |
| an invariant to protect | smart constructor, private fields | `Errors` (non-empty), `TagName`, `GeneratedModule`, `Codegen`, the generated element structs of the html and maud backends |

Collections extend, single values replace: `only`, `except` and `rename` append, `types` replaces. Setters on generated element structs follow the same rule, and they are the only way to set an element: its fields are private, so a slot or an attribute cannot skip what the setter guarantees. Attribute enums have no `Default`, because the default of an attribute belongs to the element, which writes nothing when it is unset.

## Several elements in a named slot

A named-slot setter takes one generated element, an array or a `Vec` of them, through the generated `IntoSlotted` trait. Each element carries `slot` on its root tag, so a slot that needs several children (the `nav` slot of `sl-tab-group`) is one call. Calling the setter again replaces the slot.

```rust,ignore
SlTabGroup::new()
    .nav([SlTab::new().panel("profile"), SlTab::new().panel("security")])
    .children(html! { /* the panels */ })
```

## Untrusted manifests

A manifest is input from the author of a component library, and the generated code lands in your crate. Generation keeps its text out of code: identifiers come from filtered ASCII names, and strings are written as Rust literals. An attribute or slot name with a character that is unsafe in markup (whitespace, control characters, `"'<>/=` and braces) is an `InvalidName` diagnostic and gets no member. A description becomes rustdoc as inert prose: fenced blocks get the info string `text`, so `cargo test` runs no doctest from a manifest, indentation is capped so no indented code block forms, and `<`, `&` and `[` are escaped outside code spans, so no HTML survives and no link resolves to an item (`[text](https://…)` links stay).

For a build script, `sofi::html::build("custom-elements.json")` is `Codegen::file("elements.rs", Elements::new(manifest)).run()`, and each backend module (`sofi::maud`, `sofi::leptos`, `sofi::dioxus`) has the same alias and `build` for its backend.
