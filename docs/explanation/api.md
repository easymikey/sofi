# The public API

The API of `sofi-core` keeps three roles apart. `Elements` says what to generate: a manifest path plus optional `only`, `except`, `rename` and `types` settings. `Plan` says where it goes: `Plan::file`, `Plan::modules` or `Plan::features` place an `Elements` description. `run`, `write_to` and `check` are the effect: they read, generate and write, or only report. Building an `Elements` or a `Plan` reads nothing, so one `Plan` serves all three effects, and every failure of every manifest arrives together from the effect.

`Elements::generate` gives a `Generated` (one module, opaque); `diff`, `Linter::new` and `CustomDataData::from` read it for the CLI's `diff`, `lint` and editor data.

## Construction rule

| Situation | Shape | Examples |
| --- | --- | --- |
| one required argument plus optional settings | a value with consuming `self -> Self` combinators, then a terminal call | `Elements::new(path).only(..).rename(..)`, `SlButton::new().variant(..)` |
| a choice among a few shapes, every part required | one constructor function per variant | `Plan::file(path, elements)`, `Plan::modules(dir, elements)`, `Plan::features(dir, elements)` |
| values that combine | `Default` + `FromIterator<Self>` + `From<[Self; N]>`; no `Add` | `Plan`, the generated children type |
| an invariant to protect | smart constructor, private fields | `Errors` (non-empty), `TagName`, `Generated`, `Plan` |

Collections extend, single values replace: `only`, `except` and `rename` append, `types` replaces. Setters on generated element structs follow the same rule.

For a build script, `sofi_core::html::build("custom-elements.json")` is `Plan::file("elements.rs", Elements::new(manifest)).run()`, and each port crate has the same alias and `build` for its backend.

Decisions behind this shape are in [decisions](decisions/).
