# Changelog

## Unreleased
- maud backend moved to `sofi_maud::MaudBackend` in the new `sofi-maud` crate; build scripts call `sofi_maud::builder(..)` and need only `sofi-maud` as a build-dependency.
- Ports re-export `Builder` and `Error`: `sofi_maud::Error`, `sofi_leptos::Error`, `sofi_dioxus::Error`.
- leptos backend moved to `sofi_leptos::LeptosBackend` in the new `sofi-leptos` crate; build scripts call `sofi_leptos::builder(..)` and need only `sofi-leptos` as a build-dependency.
- dioxus backend moved to `sofi_dioxus::DioxusBackend` in the new `sofi-dioxus` crate; build scripts call `sofi_dioxus::builder(..)` and need only `sofi-dioxus` as a build-dependency.
- `Error::SplitBackend` names the backend capitalised and says to write one file (drop `--split` / `Builder::split`).
- Breaking: `--backend core` and `backend = "core"` in the config are now `html`; `Options::backend` is a `&dyn Backend` (default `&HtmlBackend`) and `BackendKind` is gone; `Builder::backend` takes `impl Backend + 'static`; IR enums are no longer `#[non_exhaustive]`.
- JSON diagnostics: `skipped_name` is `invalid_markup_name` and `invalid_tag` is `invalid_markup_tag`, both with `backend`.
- Library: `Error` is `#[non_exhaustive]`; new `Error::DuplicateBody` (a port emitted two markup bodies under one placeholder), `Error::PlaceholderInText` (a doc, a string or a body contains a placeholder) and `Error::UnmatchedPlaceholder` (a placeholder missing, repeated or without a body); `Backend` requires `Send`.

- Dioxus backend: slot fields keep their plain name when a property has the same name (`SlCopyButton` ×3, `SlDropdown::trigger`, `SlImageComparer::handle`, `SlSplitPanel::divider`, `SlTabGroup::nav`; they were `*_slot`), because props have their own namespace.

## 0.1.0

First release. Pre-generated crates for Shoelace, Web Awesome and Material Web are postponed until after 0.1.0.

### Added
- `sofi gen`: one Rust module per `custom-elements.json`, several manifests at once, `--tags`/`--exclude-tags` globs, `--check` with a unified diff per differing file, `--quiet`, and the `.d.ts` directory from `types` in package.json.
- Elements: a struct per element with attributes from members, superclasses and mixins, and a `Display` that writes the element's HTML.
- Types: literal, numeric and mixed unions as enums; arrays, readonly arrays, tuples with optional and rest elements, object types, `Record` and index signatures written as JSON; TS enums; named types resolved from the package's `.d.ts` files and from dependency packages and their dependencies; generic types instantiated with concrete arguments; `String`, `Number` and `Boolean` wrappers like the keywords.
- Properties: JS properties and host types listed in `PROPERTIES`.
- Events: typed details, `EVENTS` and event name enums, `CustomEvent` unions as a detail union, and `from_event` for flat object details in client backends.
- Style: slots, CSS parts, custom properties and custom states.
- Names: one registry names every type and field, transliterates non-ASCII names and reserves `XProps` and the Dioxus `key` prop.
- Backends: `--backend maud` adds `maud::Render`, `--backend dioxus` a component per element with `on_<event>` props and read-write properties set on mount, `--backend leptos` a module of leptos components.
- Diagnostics as data from `sofi_core::generate_with`; the CLI warns one line each, including unresolved types and function members dropped from object types.

### Fixed
- Numbers are written like JS `String(n)`, including `NaN` and `Infinity`.
- Enum values stay raw and are escaped only in HTML output.
- Generated code keeps compiling on duplicate tags, attributes and slot names.
