# Type mapping

Attribute, property and event detail types are parsed from the manifest's type text and resolved against the package's `.d.ts` files.

| TypeScript | Rust |
| --- | --- |
| `string` | `String` |
| `number` | `f64` |
| `boolean` | `bool` (a boolean attribute) |
| `'a' \| 'b'` | enum with `as_str`; `html!` also accepts checked `"a"` and `"b"` string literals |
| `string & {} \| 'a'` and open string unions | enum with a `String` fallback variant; `html!` lowers literals at compile time |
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

## Declaration-only libraries

When a package lacks a Custom Elements Manifest, Sofi can read tag-to-class
entries from `HTMLElementTagNameMap` in its TypeScript declarations. The tag is
the template name; the referenced class supplies the public type information.
Use `types` in `sofi.toml` to point at a nonstandard declaration directory.

## Event detail names

Generated detail types use the element's Rust name and the event name, followed by `Detail`. When an event starts with the first segment of its element's tag followed by `-`, the detail type name drops that prefix. For example, `ui-select` on `ui-list` generates `UiListSelectDetail`. If `UiListSelectDetail` is already taken, the generator uses the full event name as the base, `UiListUiSelectDetail` in this example.

## Lints

Generated items carry `#[allow(dead_code)]` so crates that use only some elements compile without unused-code warnings. Manifest items marked deprecated still trigger `deprecated` on user-facing builders, attributes, and variants; generated impls that touch those items carry `#[allow(deprecated)]`. sofi's own test manifests compile in the unpublished crate `sofi-compile-tests` (`tests/compile`), whose build script generates them into `OUT_DIR` for Maud and whose `[lints]` table lists what generated code trips.
