# Changelog

## Unreleased
- New `Diagnostic::InvalidPackageJson { path, problem }`: a package.json that is not valid JSON is reported instead of silently ignored; package.json is parsed once.

### Security
- Workspace lints forbid `unsafe_code`; `deny.toml` checks advisories, licenses and sources, and `cargo deny check` runs in `just gate` and CI.
- Attribute and slot names of a manifest that are empty or hold whitespace, control characters or `"'<>/=` are skipped with the new `Diagnostic::InvalidName { tag, name }`, and the generated `write_pairs` skips `data`/`aria`/`extra` pairs with such names, so neither can inject attributes into the markup.
- Manifest text can no longer inject cargo instructions: every diagnostic line a build script prints starts with `cargo::warning=` (text is split at `\n` and `\r`), diagnostics quote module paths and member names with `{:?}`, and the CLI drops control characters (ANSI/OSC) from text output.
- Hostile manifests no longer blow up time or stack: `Names::fresh` is linear for repeated names, a bare `\r` in a description is a line break in the generated rustdoc instead of breaking the compile, and the superclass walk, the `.d.ts` import closure and the generated `module_imports` are iterative.

### Library
- Breaking (JSON too): `Diagnostic::Unresolved { tag, names }` comes once per element and names the attributes and properties typed `Unknown` (`<sl-x> a, b typed Unknown`) instead of one total `count`.
- An element whose manifest declares no slots gets the default slot: `children` field and setter (`MdFilledButton::new().children("Save")`), and the linter accepts `slot=""` under it.
- `Diagnostic::UnusedGlob { glob, closest }` reports an `only` or `except` glob that matches no tag of the manifest, with the manifest tag within edit distance 2 of the glob without its `*`s as a suggestion: `tag glob "sl-buton" matches no tag; did you mean "sl-button"?`.
- Edit distance for did-you-mean suggestions comes from `strsim` instead of a hand-written Levenshtein.
- Breaking: `Diagnostic::Unsupported` and `Diagnostic::UnknownDependency` carry `TagName` tags; new `Diagnostic::InvalidDependency` reports a manifest dependency that is no custom element name, which used to be skipped silently.
- Breaking: `Linter` has no lifetime parameter; it owns what it checks with.
- `diff(&old, &new)` compares two `Generated` modules, `Linter::new(&generated).check(source, syntax)` lints markup against one and `EditorData::from(&generated)` gives its editor metadata; they replace the JSON-string `diff` (`lint` and `editor_data` stay for now).
- Breaking: `Builder` is gone; a build script describes elements with `Elements` and places them with `Plan`, or calls `build(manifest)` for the defaults.
- Ports `sofi-maud`, `sofi-leptos` and `sofi-dioxus` export `Elements`, `build`, `Errors` and `Plan`; a build script needs only the port as a build-dependency.
- `Elements::only` and `Elements::except` take tag globs, `Elements::rename(from, to)` renames tags (the first matching rule wins, patterns hold zero or one `*`), `Elements::types` sets the `.d.ts` directory.
- `Plan::file`, `Plan::modules` and `Plan::features` place a module; `Plan::run` writes under `OUT_DIR` (split modules linked with `include!`), `Plan::write_to` under a directory, `Plan::check` writes nothing; each returns the `Effect`s (`Write`, `Remove`, `Keep`, `Warn`, `Features`).
- Split `mod.rs` re-exports carry `#[allow(unused_imports)]`, so a modules layout passes `deny(warnings)`; `Plan::run` prints the `[features]` table to add to Cargo.toml as `cargo::warning=` lines.
- A file that sofi did not generate is never overwritten.
- Breaking: `Plan::inputs` is gone; a successful run returns the files it read as `Effect::Input { path }` (manifests, package.json, `.d.ts` files, each once), `Plan::run` prints its `cargo::rerun-if-changed=` lines from them (and from the manifests of a run that failed), and `Effect` is `#[non_exhaustive]`.
- `Errors` holds every problem of a plan at once (bad glob, bad rename, placement, missing manifest), each naming its manifest; nothing is written when any failed.
- Breaking: backends are `Html`, `Maud`, `Leptos` and `Dioxus` (`HtmlBackend`, `MaudBackend`, `LeptosBackend`, `DioxusBackend` are gone); `Backend` describes its profile with associated consts and requires `Debug` and `Send`.
- Breaking: `Backend::diagnostics` is `Backend::unsupported(&self, &Element) -> Vec<Unsupported>`; core adds the tag and backend name; `Unsupported` is at the crate root.
- `Error` and `Diagnostic` are `#[non_exhaustive]`; new `Error::DuplicateBody`, `Error::PlaceholderInText` and `Error::UnmatchedPlaceholder`.
- Breaking: `BackendKind` is gone; IR enums are no longer `#[non_exhaustive]`.
- Breaking: `LayoutSupport`, `Backend::layouts` and `Error::SplitBackend` are gone: every backend supports every layout. Leptos and dioxus work with `Plan::modules`, `Plan::features` and `--layout modules`; each file gets the formatted `view!` and `rsx!` bodies of its components.
- A rename of a dependency that a backend without scripts (leptos, dioxus) does not emit is a `UnusedRename` warning, no longer a `RenamedTag` error.

### Generated code
- Html and maud: named slot content renders inside `<span slot="…" style="display:contents">` like leptos (`SlCard::new().footer("Total")` lost its slot and landed in the default slot).
- Html and maud element structs have `new()` and one setter per field; leptos and dioxus structs have neither (`Backend::SETTERS`, `Setters::Omitted`), so their generated files shrink by about 3.8k lines each for shoelace.
- Every element struct converts into `Html`; `Html` collects from an iterator or an array of parts, concatenated in order (`SlButton::new().children([Html::from("Inbox "), badge.into()])`); a marker trait `Renders` backs the blanket `From`.
- Dioxus: slot fields keep their plain name when a property has the same name (were `*_slot`).
- An attribute named `default` gets the setter `default_2` (it shadowed `Default::default`, so `new()` failed to compile); the generated macro is `__sofi_globals!` and is `#[allow(unused_macros)]` in the features layout.

### CLI
- `sofi lint --rename foo` (no `=`) is an error naming the rule and `FROM=TO`, as in `sofi gen`; it used to rename to an empty tag. A bad rule in `sofi.toml` is a config parse error.
- Breaking: `--backend core` and `backend = "core"` are `html`.
- Breaking, `sofi gen`: `--only`, `--except` and `--rename 'sl-*=acme-*'` (repeatable) replace `--tags`, `--exclude-tags`, `--tag-prefix-from`, `--tag-prefix-to` and `--tag-suffix`; `sofi diff` takes `--only` and `--except`.
- Breaking, `sofi lint`: `--rename 'sl-*=acme-*'` (repeatable) replaces `--tag-prefix-from`, `--tag-prefix-to` and `--tag-suffix`.
- Breaking, `sofi gen`: `--layout file|modules|features` replaces `--split` and `--features`; `--print-features` needs the `features` layout, in `sofi.toml` mode for every entry.
- Breaking, `sofi.toml`: keys `only`, `except`, `rename` (a list of `"from=to"`) and `layout` replace `tags`, `exclude_tags`, `tag_prefix_from`, `tag_prefix_to`, `tag_suffix`, `split` and `features`.
- `sofi gen` reports every problem together and writes nothing when any failed; `sofi.toml` problems name the entry (`sofi.toml [[gen]] #2: ..`) and say `output` and `layout`.
- Breaking, `--format json` lines: `{"kind":"write","path":..,"diff":..}`, `{"kind":"remove","path":..}`, `{"kind":"keep","path":..}`, `{"kind":"warn","manifest":..,"diagnostic":{..}}`, `{"kind":"error","message":..}`; `skipped_name` and `invalid_tag` are one `unsupported` diagnostic with `backend`, `tag` and `what`; an invalid package.json is diagnostic `invalid_package_json`.
- Breaking: exit status of every subcommand is 0 clean, 1 drift under `--check`, a breaking change or a lint finding, 2 error (was 1).
- `sofi gen --watch` generates once per change (it generated twice) and prints `sofi: an input changed, generating again` (`{"kind":"regenerated"}` with `--format json`) before each rerun.
- `sofi gen --check` lists each file to be written or removed.

### Security
- Breaking: `TagName` is the HTML standard's valid custom element name (a lowercase ASCII letter, then lowercase ASCII letters, digits, `-`, `.`, `_` and the non-ASCII PCENChar letters, with a `-`; no other ASCII punctuation); a manifest tag with quotes, braces, `!` or comment markers (`x-{include_str!("/etc/passwd")}`) used to be spliced as text into the `view!` and `rsx!` bodies, so a hostile manifest could run `include_str!` or `env!` in the build that compiles the output. Such a tag is now an `InvalidTag` diagnostic and gets no component; tag globs and rename results follow the same grammar.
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
