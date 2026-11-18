# The public API

The API of `sofi` keeps three roles apart. `Elements` says what to generate: a manifest path plus optional `only`, `except`, `rename` and `types` settings. `Codegen` says where it goes: `Codegen::file`, `Codegen::modules` or `Codegen::features` place an `Elements` description. `run` and `write_to` are the effect: they read, generate and write; `output` only generates and returns the wanted files, which `reconcile` compares with a disk. Building an `Elements` or a `Codegen` reads nothing, so one `Codegen` serves all three, and every failure of every manifest arrives together from the call.

`Elements::generate` gives a `Generated` (one module, opaque); `diff`, `Linter::new` and `CustomDataData::from` read it for the CLI's `diff`, `lint` and editor data.

## Construction rule

| Situation | Shape | Examples |
| --- | --- | --- |
| one required argument plus optional settings | a value with consuming `self -> Self` combinators, then a terminal call | `Elements::new(path).only(..).rename(..)`, `SlButton::new().variant(..)` |
| a choice among a few shapes, every part required | one constructor function per variant | `Codegen::file(path, elements)`, `Codegen::modules(dir, elements)`, `Codegen::features(dir, elements)` |
| values that combine | `Default` + `FromIterator<Self>` + `From<[Self; N]>`; no `Add` | `Codegen`, the generated children type |
| an invariant to protect | smart constructor, private fields | `Errors` (non-empty), `TagName`, `Generated`, `Codegen` |

Collections extend, single values replace: `only`, `except` and `rename` append, `types` replaces. Setters on generated element structs follow the same rule.

For a build script, `sofi::html::build("custom-elements.json")` is `Codegen::file("elements.rs", Elements::new(manifest)).run()`, and each backend module (`sofi::maud`, `sofi::leptos`, `sofi::dioxus`) has the same alias and `build` for its backend.
