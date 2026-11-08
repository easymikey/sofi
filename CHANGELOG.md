# Changelog

## Unreleased

### Library
- Breaking: `Builder` is gone; a build script describes elements with `Elements` and places them with `Plan`, or calls `build(manifest)` for the defaults.
- Ports `sofi-maud`, `sofi-leptos` and `sofi-dioxus` export `Elements`, `build`, `Errors` and `Plan`; a build script needs only the port as a build-dependency.
- `Elements::only` and `Elements::except` take tag globs, `Elements::rename(from, to)` renames tags (the first matching rule wins, patterns hold zero or one `*`), `Elements::types` sets the `.d.ts` directory.
- `Plan::file`, `Plan::modules` and `Plan::features` place a module; `Plan::run` writes under `OUT_DIR` (split modules linked with `include!`), `Plan::write_to` under a directory, `Plan::check` writes nothing; each returns the `Effect`s (`Write`, `Remove`, `Keep`, `Warn`, `Features`).
- A file that sofi did not generate is never overwritten.
- `Errors` holds every problem of a plan at once (bad glob, bad rename, placement, missing manifest), each naming its manifest; nothing is written when any failed.
- Breaking: backends are `Html`, `Maud`, `Leptos` and `Dioxus` (`HtmlBackend`, `MaudBackend`, `LeptosBackend`, `DioxusBackend` are gone); `Backend` describes its profile with associated consts and requires `Debug` and `Send`.
- Breaking: `Backend::diagnostics` is `Backend::unsupported(&self, &Element) -> Vec<Unsupported>`; core adds the tag and backend name; `Unsupported` is at the crate root.
- `Error` and `Diagnostic` are `#[non_exhaustive]`; new `Error::DuplicateBody`, `Error::PlaceholderInText` and `Error::UnmatchedPlaceholder`.
- Breaking: `BackendKind` is gone; IR enums are no longer `#[non_exhaustive]`.
- Breaking: `LayoutSupport`, `Backend::layouts` and `Error::SplitBackend` are gone: every backend supports every layout. Leptos and dioxus work with `Plan::modules`, `Plan::features` and `--layout modules`; each file gets the formatted `view!` and `rsx!` bodies of its components.
- A rename of a dependency that a backend without scripts (leptos, dioxus) does not emit is a `UnusedRename` warning, no longer a `RenamedTag` error.

### Generated code
- Html and maud element structs have `new()` and one setter per field; leptos and dioxus structs have neither (`Backend::SETTERS`, `Setters::Omitted`), so their generated files shrink by about 3.8k lines each for shoelace.
- Every element struct converts into `Html`; `Html` collects from an iterator or an array of parts, concatenated in order (`SlButton::new().children([Html::from("Inbox "), badge.into()])`); a marker trait `Renders` backs the blanket `From`.
- Dioxus: slot fields keep their plain name when a property has the same name (were `*_slot`).
- An attribute named `default` gets the setter `default_2` (it shadowed `Default::default`, so `new()` failed to compile); the generated macro is `__sofi_globals!` and is `#[allow(unused_macros)]` in the features layout.

### CLI
- Breaking: `--backend core` and `backend = "core"` are `html`.
- Breaking, `sofi gen`: `--only`, `--except` and `--rename 'sl-*=acme-*'` (repeatable) replace `--tags`, `--exclude-tags`, `--tag-prefix-from`, `--tag-prefix-to` and `--tag-suffix`; `sofi diff` takes `--only` and `--except`.
- Breaking, `sofi gen`: `--layout file|modules|features` replaces `--split` and `--features`; `--print-features` needs the `features` layout, in `sofi.toml` mode for every entry.
- Breaking, `sofi.toml`: keys `only`, `except`, `rename` (a list of `"from=to"`) and `layout` replace `tags`, `exclude_tags`, `tag_prefix_from`, `tag_prefix_to`, `tag_suffix`, `split` and `features`.
- `sofi gen` reports every problem together and writes nothing when any failed; `sofi.toml` problems name the entry (`sofi.toml [[gen]] #2: ..`) and say `output` and `layout`.
- Breaking, `--format json` lines: `{"kind":"write","path":..,"diff":..}`, `{"kind":"remove","path":..}`, `{"kind":"keep","path":..}`, `{"kind":"warn","manifest":..,"diagnostic":{..}}`, `{"kind":"error","message":..}`; `skipped_name` and `invalid_tag` are one `unsupported` diagnostic with `backend`, `tag` and `what`; an invalid package.json is diagnostic `invalid_package_json`.
- Breaking: exit status of every subcommand is 0 clean, 1 drift under `--check`, a breaking change or a lint finding, 2 error (was 1).
- `sofi gen --check` lists each file to be written or removed.

### Migration
- `sofi_core::builder(m).backend(HtmlBackend).write()` → `sofi_core::html::build(m)?` or `Plan::file("elements.rs", html::Elements::new(m)).run()?`
- `sofi_maud::builder(m)..` → `sofi_maud::build(m)?` or `sofi_maud::Plan::file(.., sofi_maud::Elements::new(m)).run()?` (same for leptos and dioxus)
- `Builder::tags(g)` / `exclude_tags(g)` → `Elements::only(g)` / `Elements::except(g)`
- `Builder::tag_prefix(from, to)` / `tag_suffix` → `Elements::rename("from*", "to*")`
- `Builder::split()` → `Plan::modules(..)`; features → `Plan::features(..)`
- `HtmlBackend` / `MaudBackend` / `LeptosBackend` / `DioxusBackend` → `Html` / `Maud` / `Leptos` / `Dioxus`
- `--tags` / `--exclude-tags` → `--only` / `--except`; `--tag-prefix-from a --tag-prefix-to b` → `--rename 'a*=b*'`
- `--split` / `--features` → `--layout modules` / `--layout features`
- `backend = "core"` → `backend = "html"`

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
