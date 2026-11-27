# Type mapping

Attribute, property and event detail types are parsed from the manifest's type text and resolved against the package's `.d.ts` files.

| TypeScript | Rust |
| --- | --- |
| `string` | `String` |
| `number` | `f64` |
| `boolean` | `bool` (a boolean attribute) |
| `'a' \| 'b'` | enum with `as_str` |
| `number \| 'auto'` and other mixed unions | enum with a `Number(f64)` or `Text(String)` variant |
| `T \| undefined`, `T \| null`, optional | `Option<T>` |
| `T[]`, `readonly T[]`, `Array<T>` | `Vec<T>`, written as JSON |
| `[A, B?, ...C[]]` | tuple struct, optional elements as `Option`, the rest as a spread field |
| `{ a: string }`, interfaces | struct, written as JSON |
| `Record<string, T>`, index signatures | `BTreeMap<String, T>`, written as a JSON object |
| TS `enum` | enum named after the members |
| generic types with concrete arguments, or defaults for missing ones | the instantiated struct or enum |
| `CustomEvent<T>` | event variant with a detail type `T` |
| DOM and other JS-only types (`HTMLElement`, `Date`) | a property set on the client only |
| anything else | `Unknown`, counted in a diagnostic |

## Event detail names

Generated detail types use the element's Rust name and the event name, followed by `Detail`. When an event starts with the first segment of its element's tag followed by `-`, the detail type name drops that prefix. For example, `ui-select` on `ui-list` generates `UiListSelectDetail`. If `UiListSelectDetail` is already taken, the generator uses the full event name as the base, `UiListUiSelectDetail` in this example.

## Lints

Generated code carries no `#[allow]` or `#[expect]`, so the lints of the crate that declares the module apply to it. A crate that uses only some elements allows `dead_code` on the module (`#[allow(dead_code)] mod ui_kit;`) or generates with `--layout features`. Manifest items marked deprecated make the generated impls use deprecated items, which `deprecated` reports; allow it on the module too. In the dioxus and leptos `components` module `use super::*;` is unused when no element has typed props. sofi's own test manifests compile in the unpublished crate `sofi-compile-tests` (`tests/compile`), whose build script generates them into `OUT_DIR` for each backend feature and whose `[lints]` table lists what generated code trips.
