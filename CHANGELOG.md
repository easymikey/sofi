# Changelog

## Unreleased

## 0.1.0

First release.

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
