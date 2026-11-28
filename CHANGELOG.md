# Changelog

## Unreleased

Breaking: After regenerating Leptos or Dioxus bindings, handle the `Option<T>` returned by nullable property getters. These getters return an error when the runtime supplies an undeclared `null` or `undefined` instead of a value of the declared type. Components expose `bind_value` only for a writable JavaScript field named `value` with a supported event. For an HTML attribute named `value` backed by a different JavaScript field, set the attribute and update your signal from the component event. Move registry credentials from URL queries to token settings. Add a RegistrySuffix arm to exhaustive matches on ParseError. For nullable string, number, or boolean bindings pass a Leptos `RwSignal<Option<T>>` or Dioxus `Signal<Option<T>>`. Writing `None` sends `undefined` when the declaration permits it, otherwise `null`.

### Added

- The contributor guide documents manual Linux CLI smoke tests and Windows target checks for release preparation.

### Fixed

- Cargo build scripts report both config files when a project has `sofi.toml` and `[package.metadata.sofi]`, even when the pins are invalid.
- Local releases skip the two private test crates.
- Leptos and Dioxus render valid HTML custom elements such as `<x-0b2>` and `<x-1.2>` whose tag names contain numeric fragments.
- Dioxus renders `<x-box>` with its registered name. Leptos and Dioxus preserve the exact spelling of tags with combining Unicode characters.
- The build guide shows how to catch competing project configurations before Cargo checks cached build scripts.
- Manifest diffs report changes to nullable getter signatures and the loss or addition of writable component properties.
- Two-way bindings propagate empty values between Rust and the custom element.
- Mounted getters reject undeclared null and undefined for required DOM properties such as HTMLElement.
- Imported generic types resolve supplied arguments in the caller’s declaration file and defaults in the defining file.
- Generation checks editor data paths against the Rust outputs before writing either file.
- An invalid bulk advisory response makes sofi audit exit with a lookup error.
- Registry base URLs reject query strings and fragments. Signed tarball URLs retain their query strings.
- Script loading preserves first-use order without repeatedly copying the dependency graph.
- Repeated vendoring updates Unix permissions when a source file’s contents stay the same.
- Generation checks renamed dependency tags for collisions before emitting script imports.
- Mounted getters preserve values explicitly allowed by a mixed declaration when analyzer metadata reports only `null` or `undefined`.
- Leptos and Dioxus components can use a `write-json-str` attribute alongside JSON string arrays and maps.
- Leptos and Dioxus components accept numeric `js_number` props. Dioxus components can also use `use_hook` alongside writable JavaScript properties.
- Mounted getters for fields declared solely `null`, `undefined`, or their union reject every value outside the declared type and preserve the Rust return type.
- Nested output directories use the same outermost root for generated writes and stale file removal.
- The CLI pins the generator version that supplies its internal API.
- Generating large component libraries avoids repeatedly processing imports for earlier tags.
- Shortened Dioxus component names can coexist with the mounted event type.
- Shortened component names can coexist with generated framework helpers and slot bounds.
- Leptos and Dioxus value bindings compile in Rust Edition 2021 consumers.
- Dioxus value bindings accept component props with names matching internal signal names.
- Mounted references read reflected JavaScript fields by member name, which also controls value binding.
- Mounted component references return optional values for nullable JavaScript fields.
- Cargo projects configured in package metadata stay fresh on repeated builds.
- Switching an existing entry to build-script generation clears output-only settings.
- The type mapping reference no longer warns about an unused parent import in generated components.
- Cargo build scripts retain typed generation diagnostics and their causes.
- Import map generation scales better for packages with many exact exports.
- Invalid registry arguments to `sofi add` and `sofi init` keep rejected values out of diagnostics.
- Concurrent package downloads use independent staging directories in the cache.
- Generated module cleanup checks the output directory and stale files for symbolic links before removal.
- Escape manifest names in generated Rust headers so control characters stay on the comment line.
- Registry and tarball requests match npm tokens by host, effective port, and path. Later entries override earlier credentials for the same scope.

Sofi generates typed Rust bindings from a web component library's Custom Elements Manifest. Choose HTML or Maud for markup, or Leptos or Dioxus for client components.

### Generate bindings

- Run `sofi gen` to generate every configured output, or pass one or more files after `--manifest`. Configure libraries in `sofi.toml` or the package metadata in Cargo.toml.
- Select elements with `--only` and `--except`. Rename HTML tags with `--rename`, or shorten their Rust names with `--strip-prefix`.
- Generate one file per manifest, one module per element, or modules behind individual Cargo features. The features layout can print the corresponding Cargo.toml feature table.
- Run `sofi gen --check` to diff generated files without writing. Export HTML and CSS custom data for VS Code when generating files.
- Resolve inherited attributes and mixins, event payloads, TypeScript unions, enums, arrays, tuples and object types from the manifest and local or pinned dependency declarations.
- Render default and named slots, set typed CSS custom properties, and reference shadow parts and custom states from Rust.
- Handle typed events and set JavaScript properties in Leptos and Dioxus. The optional `on_ref` callback receives a mounted handle for calling element methods and reading properties.
- Use `bind_value` to synchronize a signal with a writable value when the manifest declares a supported change or input event.

### Generate from a Cargo build script

- Alias the `sofi-cli` package as `sofi` in build dependencies and call `sofi::build()`. Configured output paths resolve under Cargo's `OUT_DIR`. Run `sofi fetch` first for registry libraries.
- Use the `sofi` library's backend-specific build functions to generate directly from a manifest. Use `Elements` and `Codegen` to configure placements, inspect generated files and diagnostics, or write the output.
- Run `sofi init` to configure a library for checked-in bindings. For a local library folder, `sofi init --build-rs` prepares a build script.

### Load elements in the browser

- The default import-map loader generates import map and module script helpers for the selected elements and their dependencies. Use `Tag::fouc_css()` to hide a tag until it is defined and its optional Lit hydration deferral ends.
- Use `--loader bundle` when the page loads the library's own script. Set `bundle = "dist/ui.min.js"` to vendor a standalone bundle. Add `assets = ["dist/ui.min.js.map"]` to copy its published source map beside it.

### Manage and inspect libraries

- Add, update or remove local and npm registry dependencies. Sofi resolves version ranges, records exact versions and SHA-512 integrity, and supports scoped registries and credentials from `.npmrc`.
- Run `sofi fetch` to populate the verified package cache and `sofi vendor` to copy browser files and configured assets into a static directory.
- Inspect pinned versions with `sofi pins`, explain dependency chains with `sofi why`, and remove unused pins with `sofi prune`. Check newer versions with `sofi outdated` and known advisories with `sofi audit`.
- Compare two manifests with `sofi diff`, or check markup against a manifest with `sofi lint`. Request JSON lines for machine-readable reports and diagnostics.
- Generate shell completion scripts with `sofi completions` and manual pages with `sofi man`.

### Pre-release migration history

Use these notes when updating from a pre-release checkout. They record changes between development revisions, including flags and APIs that later revisions replaced. The sections above describe the interfaces shipped in 0.1.0.

Breaking: Leptos and Dioxus named-slot component props now wrap their content in a `<span slot="…" style="display:contents">`, like the existing `_markup` props. Remove the manual slot attribute from children passed through these props. Both `::slotted()` and `assignedElements()` see the span. For a parent that accepts default children, passing a child there with an explicit `attr:slot` (Leptos) or `slot` (Dioxus) keeps its element as a direct child.

Breaking: When constructing `sofi_core::cli::Update`, import `sofi_core::report::Format` and set `format` to `Format::Text` for the default output or `Format::Json` for JSON.

Breaking: For `sofi gen`, pass the values of `--manifest`, `--only`, `--except`, or `--rename` after one occurrence, for example `sofi gen --manifest a.json b.json -o src/generated`. Comma-separated globs still work. Use `--config` only for config-based generation and request editor data only when writing.

#### Fixed

- Dioxus server rendering accepts string-valued JavaScript properties. The component converts them after its DOM element mounts.
- `sofi gen --help` describes the Cargo.toml and JSON output of `--print-features`.
- Leptos bindings delegate the native `change` event when the `delegation` feature is enabled, so `stopPropagation()` on an ancestor prevents the callback.
- Leptos generation skips unhyphenated attribute names beginning with `on` regardless of case, including `once`. Manifest events still generate typed callbacks.
- Use `url` 2.5.9 or later to address RUSTSEC-2026-0592.
- Generated Leptos components mount with more than 26 bindings and set DOM attributes under the names declared in the manifest.
- Browser import maps resolve explicit dependency subpaths such as `@floating-ui/utils/dom` to files declared in the vendored package's `exports`.
- A collision between shortened event names in tuple or map payloads keeps the full event prefix for the affected payload.
- CLI JSON diagnostics preserve causes, labels and related diagnostics when a message contains a control character.
- CLI diagnostics in JSON mode are compact objects with a `kind`. A diagnostic without its own help uses the nearest cause with help, for example when `sofi why` finds no entry that needs the package.
- `sofi why --format json` includes `"kind":"chain"` in each dependency-chain record.
- The glossary and `sofi update` help call the size of a change its magnitude and use the output labels `major` and `minor`.
- `installed <package>` is told as an `Event` (`Event::Installed`) only when a package is downloaded, under the usual verbosity: `-q` hides it and a cache hit does not say it. It was printed as `installing <package>` always.
- The warnings of a report (`sofi update` not comparing the elements of a dependency) go to stderr, drawn in the chosen `--format` like errors, where they went to stdout as text.
- `wrote <file>` is said once, and only for a file whose bytes changed: `sofi init --build-rs` no longer says `wrote build.rs` twice, and an entry added again unchanged writes and says nothing. The summary of `sofi vendor` for a library folder names `<name>@<version>`, as the directory it writes to does, where it named the folder.
- An IO failure reads one way in every message: the operating system's text with its code, `No such file or directory (os error 2)`, where `sofi lint` and the shell's reads printed Rust's `entity not found`. `sofi_core::file::Cause` is a struct with `From<&std::io::Error>`, `From<std::io::ErrorKind>` and `Cause::NOT_FOUND`, in place of the `ErrorKind` tuple.
- `sofi add lit --registry URL` says `--registry routes a scope, and lit has none`, where it said `lit has no scope for --registry to registry`.
- The messages of `remove`, `update`, `why`, `outdated`, `gen` and `config::Error` name the table and the file in use: `[package.metadata.sofi.dependencies] of Cargo.toml` where they said `[dependencies]` or `[pins]`, which are right only for a `sofi.toml`. `config::Section::in_file` spells the table in one place; `remove::Error`, `update::Error::UnknownPackage`, `config::Error::DependenciesNotATable` and `generate::Problem::NotPinned` hold the config path; the help of a generator flag without manifests no longer names `sofi.toml`.
- `sofi gen -q` prints the warnings and the kept files, as `-q` promises (`Print warnings and results only`), where it hid them; `sofi_core::cli::Generate::quiet` and `sofi_core::exchange::Run::quiet` are gone.
- `Errors` shows the reason: its `Display` and `Debug` write one line per error with its causes joined by `: ` (`cannot generate from a.json: renaming <ui-badge> ...`), an identical line once, so a build script that returns `Errors` from `main` no longer prints only `cannot generate from a.json`.
- Breaking (JSON too): `Diagnostic::Unresolved { tag, member, name, ty }` is one per attribute or property and reads `<ui-card> property header: type "TemplateResult" is not modelled`, with the type as the manifest writes it; `sofi::Member` says which. A backend that does not read properties (html, maud) gets none for them, and one manifest placed several times in one `Codegen` warns once.
- A rename that gives two kept elements one tag (`--rename 'sl-*=x-*'` over a manifest with `sl-button` and `x-button`) is the new `Error::RenameCollision`, naming both tags and the rule, where one struct used to render the other element.
- A build script no longer prints `cargo::rerun-if-changed=` for a path with a `\n` or `\r`, which could start another cargo instruction; a `cargo::warning=` names the path escaped.

- The `#[deprecated(note = ..)]` text of a manifest is one line of inert markdown, like the doc text: lines are joined and `<`, `&` and `[` are escaped outside code spans.

#### Added
- `sofi gen --loader bundle` generates element bindings for pages that load the library’s own script. In `sofi.toml`, set `loader = "bundle"` and select a standalone file with `bundle = "dist/ui.min.js"` to vendor only that file for the library. Add `assets = ["dist/ui.min.js.map"]` to copy its published source map beside it.
- `sofi gen --strip-prefix sl-` generates `Button` for `<sl-button>`. Set `strip-prefix` per dependency in TOML or call `Elements::strip_prefix` in a build script.
- `sofi update --format json` prints pin changes followed by element changes on stdout and sends progress and diagnostics to stderr.
- `sofi add --format json` prints one record per pin change on stdout and sends progress and diagnostics to stderr.
- `sofi remove --format json` prints the same dropped-pin records as `prune` and reports the former generated file as an `unused_output` record.
- A named-slot setter of the generated structs takes one element, an array or a `Vec` of elements through the generated `IntoSlotted` trait, each with `slot` on its root tag: `SlTabGroup::new().nav([SlTab::new(), SlTab::new()])`. One element works as before and a second call replaces the slot. The `Slottable` trait gains `slot_html`.
- The `assets` key of an entry lists paths of the package (`assets = ["dist/assets"]`) that `sofi vendor` copies as they are, whatever their files are, to the same place under the package's vendored directory; `sofi_core::config::AssetPath` holds one.
- `sofi completions <shell>` prints the completion script of bash, zsh, fish, elvish or powershell, and `sofi man [command]` the man page of `sofi` or of one command. Both are built from the clap definitions; `just cli-docs` writes them under `target/dist/` for a release.
- `sofi man --dir <DIR>` writes the page of `sofi` and of every command into `DIR`, as `sofi.1` and `sofi-<command>.1`.
- `sofi_types::codegen::CodegenOutput` (also `sofi::CodegenOutput`) holds the wanted state of a generation: files, `[features]`, warnings and inputs. `Codegen::output` returns it without reading the target or writing, and `sofi::reconcile` says which files to write, remove and keep on a disk. A module directory is the directory of a wanted `mod.rs`.

#### Changed
- Breaking: `sofi::Backend` is sealed. Change `use sofi::backend::{Backend, Diagnostic, Html, Unsupported};` to `use sofi::{Backend, Diagnostic, Html, Unsupported};`. Select `sofi::Html` or enable the matching feature and select `sofi::maud::Maud`, `sofi::leptos::Leptos`, or `sofi::dioxus::Dioxus` in place of a custom backend.
- Breaking: the generated `importmap()`, `importmap_markup()` and `script_markup()` helpers are now `import_map()`, `import_map_markup()` and `script_tags_markup()`.
- Breaking: generated event-detail type names omit the prefix shared with the element tag. For example, `SlTabGroupSlTabShowDetail` is now `SlTabGroupTabShowDetail`. A shortened name that is already in use falls back to the full event name.
- Breaking: update references to the generated `<Element>CssVar` enum to `<Element>CssProperty` (for example, `UiBadgeCssProperty`). The generated enum docs identify CSS custom properties and shadow parts.
- Breaking: `sofi init --commit` is gone, as it was the default and did nothing; `sofi init <spec>` commits the generated file and `--build-rs` is the one flag for the other mode. The `SPEC` of `sofi init` is required by clap (`Usage: sofi init [OPTIONS] <SPEC>`), so `sofi init` with none is clap's missing-argument error. `Init::spec` is a `Spec`, `Init::commit` is gone and `init::Error::NoSpec` is gone.
- Breaking: `sofi gen` takes its manifests as the flag `--manifest <PATH>...`, where it took them as positional arguments: `sofi gen a.json -o x.rs` is `sofi gen --manifest a.json -o x.rs`. Only `sofi diff`, which needs two, takes them positionally. The `value_name` of the flag is `PATH` in all four.
- Breaking: `.style(..)` of the html and maud backends takes a generated `XStyle` directly (`From<XStyle> for String`): `.style(UiCardStyle::new().padding("2rem"))`; a string still works. A repeated custom-property setter of `XStyle` replaces its declaration (`.padding("1rem").padding("2rem")` writes `--padding: 2rem;`, last in call order) where it wrote both.
- Breaking: `ImportBase` has a private field and is made by `FromStr` (`"/vendor".parse::<ImportBase>()`), which takes a path from the root or an absolute http(s) URL and refuses `""`, `vendor`, `./x`, `/` and a prefix with a space, `?` or `#` with the new `ImportBaseProblem`; trailing slashes are dropped, so `/vendor/` is `/vendor`. `ImportBase` is `Display`.
- Breaking: `Error::Emit`, `SharedNamesElement`, `DuplicateBody`, `PlaceholderInText` and `UnmatchedPlaceholder` are gone from `Error`: each is a check of sofi's own output, now one `Error::Internal { manifest, source }` (`sofi generated invalid code for a.json; please report it`) whose `source` names the check, and `Errors` prints it on the same line. `Error::Stdout` stays: the build script of the library raises it.
- `sofi::Anonymous` exposes the credential-free URL text named by `ParseError` variants. Examples of re-exported generator types show the `sofi` import while internal doctests keep their own imports hidden.
- Breaking: what only the `sofi` command and the tests use leaves the public API of `sofi` for the `#[doc(hidden)]` module `sofi::__private`: `link_under`, `replace_file`, `write_under`, `diff`, `Change`, `Magnitude`, `Linter`, `MarkupError`, `Syntax`, `CustomDataData`, `CustomDataElement`, `CustomDataName`, `EditorAttribute`, `GENERATED_HEADER`, `package_file`, `obeys_name_law`, and `store_package`, which replaces `PackageDir::store`. Migrate internal helper imports to `sofi::__private` and `dir.store(unpack)` to `sofi::__private::store_package(&dir, unpack)`; these helpers have no compatibility guarantee. `PackageDir` remains public because `Cache::package` returns it; its read-only methods are unchanged.
- Breaking: `sofi` requires `sofi-types` at the exact version it was released with (`=x.y.z`), so a `sofi-types` release cannot change `sofi`'s API on its own. Every type in a public signature of `sofi` is named at the crate root: `Integrity` (for `Cache::package`), `Algorithm`, `PackageName`, `ParseError`, `PinDiff` and `Version` join `sofi::Pin` and `sofi::Pins`. The examples of `Errors` and the other re-exported types no longer show `sofi_types` imports.
- Breaking: the fields of the generated element structs of the html and maud backends are private; the consuming setters are the one way to set them, so `SlButton { disabled: true, ..Default::default() }` is `SlButton::new().disabled(true)`. `Slotted`, `Slottable` and `Renders` stay `pub` because the setters name them, but are `#[doc(hidden)]`. The `From<XStyle> for Option<String>` conversion is gone. The leptos and dioxus structs keep public fields, as their components are the interface.
- Breaking: attribute enums, JSON object types and the other generated JSON types no longer implement `Default`: the first variant was not the manifest's default.
- Breaking: `sofi gen --format json` writes its JSON lines to stdout, as every other command does, and a run without `--check` prints a `write`, `remove` or `keep` line per file, with the `kind` values `--check` uses; `keep` is also printed under `--check`. Errors stay on stderr. Text output is unchanged.
- Breaking: `sofi prune` with every pin needed prints `nothing to prune` (`{"kind":"nothing_to_prune"}` as JSON) and exits 0, also under `--dry-run`, where it exited 2. `prune::Error` and `command::Error::Prune` are gone.
- A package.json whose `name` is not a valid npm package name no longer names the generated module; the manifest's file stem does.
- Breaking: `Add::output` and `Init::output` are `Option<PathBuf>`, and `config::default_output` takes a `&PackageName` and returns a `PathBuf`; `config::Kind::Library::output` is `Option<PathBuf>`. A non-UTF-8 output is `config::Error::OutputNotUtf8` when written.
- Breaking: `Error`, `Errors` and `PlacementProblem` live at `sofi_types::codegen`; `sofi::Error`, `sofi::Errors` and `sofi::PlacementProblem` still name them. `Error::Pins` and `Error::Emit` hold a boxed `sofi_types::codegen::Source` in place of `toml::de::Error` and `syn::Error`, so sofi-types needs neither crate; `Error` no longer converts from `syn::Error`. `Errors::combine`, `map` and `iter` are public. `CodegenResponse::jobs` and `editor` hold `Result<_, Arc<Errors>>` in place of lines, and `Report` has an `errors` field the shell draws after `stderr`, so `Report`, `Responses`, `Generated` and `CodegenResponse` are no longer `PartialEq` or `Eq`. The shell's refusal of the jobs stays `Result<CodegenResponse, Vec<String>>`. `sofi gen` prints the same, except that when one run has a failed job and other output on stderr, the failed jobs' errors come after it.
- Breaking: `sofi_core::registry::advisory` is `sofi_core::advisory`; its `Error` is still `advisory::Error`.
- Breaking: `CodegenOutput::warnings` is `CodegenOutput::diagnostics` and `Generated::read_files: Vec<Input>` is `Generated::inputs: BTreeSet<Input>`, the names the glossary uses, as `CodegenChanges::warnings` of sofi-core is `diagnostics`; printed text and JSON do not change.
- Breaking: `Codegen::output_by_manifest` is gone: `CodegenOutput::warnings` is a `Vec<(PathBuf, Diagnostic)>`, each warning with the manifest it is about, and `Codegen::output` is the one call that generates each placement once.
- Breaking: `sofi::reconcile` returns `sofi::Reconciled { write, remove, keep }` in place of a `(write, remove, kept)` triple, so the two sets of paths cannot be swapped silently. `CodegenChanges::kept` is `keep`.
- `docs/reference/cli.md` is generated from the clap definitions (`sofi_core::cli::reference`) and a test fails when it is stale; `just cli-docs` writes it again. The prose and examples of each command moved into its `long_about` and `after_help`, so `sofi <command> --help` shows what the page showed; the JSON lines moved to `docs/reference/errors.md`. `sofi_core::app` is now `sofi_core::cli`.
- Breaking: `sofi_core::exchange::Asked`, `Answer`, `Effect` and `Kind` are replaced by `CodegenRequest`, `CodegenResponse` (the shell answers `Result<CodegenResponse, Vec<String>>`, `Refused` is the `Err`) and `CodegenChanges`, which holds what a job writes, removes, keeps and warns of as typed fields; `Generations::asked` is `request`. `sofi::GENERATED_HEADER` is public. `sofi gen` prints the same.
- A `[dependencies]` entry written as a table without `output` is read as a library whose code the build script generates, for a path or a registry source: `sofi gen` skips it and `sofi init --build-rs` writes it so. `backend`, `layout`, `types`, `only`, `except` or `rename` without `output` is the new `config::Error::KeyWithoutOutput`, which replaces `NoOutput`; `config::Dependency::Script` holds a `Source`, and `Dependency::into_source` and `config::Kind::Built` are new. The examples that use `build.rs` drop `output` and `backend`.
- `examples/browser-demo` is replaced by two standalone apps with axum and maud, `examples/lit` and `examples/lit-htmx`. Each has a `sofi.toml`, a `build.rs` and a page that loads the Lit components through `sofi vendor` and the generated import map; `lit-htmx` also vendors htmx and sets `hx-*` attributes on the typed elements. `just demo` runs `lit`.
- `examples/material-web` and `examples/lion` are two more standalone apps with axum and maud, built on `@material/web` and `@lion/ui` from the npm registry.
- Two more standalone examples, `examples/shoelace` and `examples/webawesome`, render a settings screen from registry libraries with the maud backend; `sofi gen` writes their types and `only` keeps just the components the page uses.
- Breaking: `sofi::Effect` and `sofi::FeatureTable` are gone, and so is `Codegen::check`. `Codegen::write_to` returns the `CodegenOutput` it wrote; to see what would change, call `Codegen::output` and compare it with a disk through `sofi::reconcile`. The `[features]` table is `CodegenOutput::features`. `sofi gen` prints the same, except that with several manifests in one job all warnings come before the files.
- Breaking: `Input`, `Diagnostic` and `Unsupported` live at `sofi_types::codegen`; `sofi::Input`, `sofi::Diagnostic` and `sofi::Unsupported` still name them.
- Breaking: `sofi_types::codegen::CodegenSettings` (`sofi_core::codegen`) holds the `output`, `types`, `backend`, `layout`, `only`, `except` and `rename` of a generation; `sofi_core::config::Library` and `sofi_core::exchange::Library` hold it as `settings` in place of those fields.
- Breaking: tag globs and rename rules are parsed where they are read. `sofi_types::codegen` has `TagGlob`, `GlobProblem` and `RenameProblem` (still `sofi::GlobProblem` and `sofi::RenameProblem`); `RenameRule` holds a `TagGlob` per side behind `from()` and `to()` and its parse error is `RuleError`, which replaces `NotARule`. The `only`, `except` and `rename` fields of `sofi_core` hold `Vec<TagGlob>` and `Vec<RenameRule>`, so a bad `--only`, `--except` or `--rename` flag or `sofi.toml` key fails when it is read, before any manifest is opened, with clap's `invalid value` text (the "did you mean" hint of the build-script API needs the manifest and is not given). A `--rename` target with an upper-case letter fails there too, where it used to fail as `RenamedTag`.
- Breaking: `Elements::only` and `except` take `impl IntoIterator<Item = TagGlob>` and `rename` takes `impl IntoIterator<Item = RenameRule>`, as in `.only(["sl-*".parse()?]).rename(["sl-*=acme-*".parse()?])`, in place of strings and a `from, to` pair. `Error::Glob` and `Error::Rename` are gone, and with them the upper-case "did you mean" hint of a glob; `sofi::TagGlob`, `sofi::RenameRule` and `sofi::RuleError` are exported.
- `sofi --help` is built by clap: a plain `Commands:` list in place of the groups (get a library, generate, ship, check), coloured headers, `generate` as an alias of `gen`, and the examples and documentation link after the options.
- Breaking: `Backend`, `Layout`, `RenameRule` and `NotARule` live at `sofi_types::codegen` (`sofi_core::codegen`), no longer in `sofi_core::config`. `sofi::Input::Cached` holds `id: PackageId` (also `sofi::PackageId`) instead of `name` and `version` strings; its JSON is unchanged.
- Breaking: the `package` module of sofi-types (and `sofi_core::package`) is gone; one module per concept: `package_name` (`PackageName`, `PackageId`), `range` (`Range`, `ParseError`, `Version`), `integrity` (`Integrity`), `pin` (`Pin`, `Pins`, `PinDiff`), `registry_url` (`RegistryUrl`, `TarballUrl`, `Anonymous`), `package_json` (also `Dependencies`). `sofi_core` re-exports these modules.
- Breaking: `sofi_core::lock` and `Locked` are removed; `fetch` and `vendor` start from the pins of the config file. `Report::verdict` is now `Report::status`.
- Breaking: `PackageJson` and `NotPackageJson` live at `sofi_types::package_json` (`sofi_core::package_json`), no longer in `package`.
- Breaking: `Elements::pins` takes `sofi::Pins` (re-exported from sofi-types, with `Pin`) instead of an iterator of the string-typed `sofi::Pin`.
- Breaking: `sofi init` no longer asks anything: it takes the flags and defaults (backend `html`, a committed file at the default output), and without a package or folder argument it fails and says to pass one. `--registry` now routes a scope; init no longer asks for it. `sofi_core::ask`, the prompt `Request`s and `Responses` fields, and `Plan::ask` are removed.
- Breaking: the cache is content-addressed: a package lives at `<cache>/npm/<algorithm>/<hex>`, named by its tarball integrity, and is placed only after the tarball matched it, so `.sofi-integrity` is gone and nothing is compared when reading. `Cache::package` takes an `Integrity` and `PackageDir::store` no longer takes one; `PackageDir::verified` is removed. Old `npm/<name>@<version>` directories are ignored and fetched again.
- Breaking: sofi no longer reads a library's `package-lock.json`: `sofi fetch --manifest` and `sofi vendor --manifest` resolve the `dependencies` and `peerDependencies` of the nearest `package.json` through the registry, as for a registry library, so the versions can differ from the library author's lock.
- Breaking: the build-script API (`Elements::generate`, `Codegen`) reads the `[pins]` of `sofi.toml` in `$CARGO_MANIFEST_DIR` (else the current directory) when it is not given pins with `Elements::pins`; it no longer reads a `package-lock.json`, and a `sofi.toml` that does not parse is the new `Error::Pins`.
- The package types (`PackageName`, `Range`, `Integrity`, `Pins` and the rest) live in the internal crate `sofi-types`, re-exported as `sofi_core::package`; `PinDiff::allowed` is now `Tarball::allow`.
- Breaking: a package version is one `PackageId` (`name@version`) instead of a name and a version side by side; error and progress messages now say `lit@3.3.1` where they said `lit 3.3.1`.
- Breaking: `sofi::Finding` and `FindingKind` are renamed `MarkupError` and `MarkupErrorKind`, and the error's `tag` is a `TagName`.
- Breaking: `TagName`, `Magnitude`, `Change`, `Syntax` and `MarkupError` live once in `sofi-types`, re-exported by `sofi` and `sofi-core`; `MarkupErrorKind` is merged into `MarkupError`, whose variants carry `line` and `tag` (read them with `line()` and `tag()`), and `Change::tag` is a `TagName`. `sofi_core::elements::Tag` is gone, and the core's `MarkupError` with its file is `FileMarkupError`.
- Libraries declare Rust 1.88 and executable packages declare Rust 1.100 as their minimum; development uses stable and `just msrv` checks members separately.
- Project setup and CI run the pinned `prek` through `cargo bin`; a global `prek` installation is no longer required.
- Breaking: the generator and the maud, leptos and dioxus backends ship inside `sofi`; the crates `sofi-codegen`, `sofi-maud`, `sofi-leptos` and `sofi-dioxus` are gone, and the backends are the features `maud`, `leptos` and `dioxus` of `sofi`.
- Breaking: the build-script type `sofi::Plan` (`sofi_codegen::Plan`) is renamed `Codegen`; its constructors keep their names.
- Breaking: crate `sofi-core` is renamed `sofi-codegen`; the name `sofi-core` now holds the pure core of the command line.
- Breaking: the binary moves to crate `sofi-cli` (`cargo install sofi-cli`); `sofi` is the library for build scripts.
- Breaking: `Written` is exported from `sofi_codegen::backend` (next to `AttributeKind`), no longer from the crate root.
- `sofi gen` writes the files itself from the `Effect`s `Codegen::check` returns; `sofi-codegen` computes, the binary applies. `Codegen::write_to` and `Codegen::run` remain for library and build-script use.

#### Fixed
- Files are written whole or not at all: each goes to a uniquely named temporary file beside its place and is renamed into it, so an interrupted write no longer leaves a truncated file that a later run refuses as `NotGenerated`, and a `<file>.tmp` of the user or a concurrent run is no longer clobbered. `Codegen::write_to` and `run` write every file first and move them in with `mod.rs` last, so a failing write leaves the earlier files as they were. `sofi gen` with flags, the editor data and every rewrite of the binary use the same replace; `sofi::replace_file` is new.
- No write goes through a symbolic link below an output or vendor directory: a link at a generated or vendored file, or at a directory between the directory and the file, fails as `Error::Symlink` / `file::Error::Symlink` naming the link, so a vendored `run.sh` that links to `~/.bashrc` is no longer written to or given a mode. The directory itself may be a link, and `sofi.toml`, `Cargo.toml` and `.npmrc` that are links keep their link. `sofi::write_under` and `sofi::link_under` are new; `Report::generated_under` and `CodegenChanges::root` carry the directory to the shell.
- A build script reruns after `sofi fetch` fills a missing dependency, and when a `.d.ts` or the package.json next to the manifest it looked for appears: it watches the cache directory of each uncached pin and the best candidate of each specifier that led nowhere, as `Input::Absent { path }`. Cargo reruns a script while a watched path is missing. Outside a build script (no `CARGO_MANIFEST_DIR`) the pins are no longer read from the `sofi.toml` or `Cargo.toml` of the current directory.
- Placement and output paths are compared in one normal form (`.` dropped, `..` resolved, case folded; `sofi_types::paths`). A `Codegen` path with `./` is stored without it, so its files are not rewritten on every run and its stale files are removed; two placements that differ only in case are `PlacementProblem::Overlaps` on every OS, and two config entries whose outputs are `src/ui.rs` and `./src/ui.rs` or `out/../src/ui.rs` fail as overlapping.
- A request takes the `.npmrc` token whose key is the longest prefix of its URL, as npm does, so a tarball served under another path than its registry (a GitLab group registry serves them under `/projects/<id>/`) is no longer refused with 401; a host without a key still gets no token, and a redirect carries none. `exchange::Registry` holds `tokens: npmrc::Tokens` in place of `token`, with `token` and `tarball_token`; `TarballUrl::token_key` is new.
- An integrity with two different digests of its strongest algorithm is refused (`ParseError::IntegrityAmbiguous`): a tarball that matched either was stored under the directory of the smaller one, so a hostile pin could fill the directory of a real package. `Integrity::digests` is gone; `Integrity::digest` is the one digest.
- Unpacked files are 0o644, or 0o755 when the tarball entry has any execute bit, as npm does; a tarball no longer plants 0o777 files in the cache. `sofi vendor` copies a file without the write bits of group and others and without setuid, setgid and sticky. A tarball of more than 100,000 entries is an unreadable archive. A request to an https registry or tarball stays on https through redirects.
- A download that fails on this machine or in the archive is no longer reported as `the registry did not answer`: `fetch::Error::Store` names the cache path (read-only, disk full), and `RegistryError::Archive`, `NotPackument` and `NoVersion` say that the tarball is not a readable archive, the packument is not valid, or the release is not listed.
- A tarball is hashed with the algorithm of its integrity, so a `sha256-` or `sha384-` pin no longer fails as a mismatch. An integrity whose digest is not as long as its algorithm (`sha512-AQID`) is refused when read, as `ParseError::IntegrityLength`; of several hashes of the strongest algorithm all are kept, and a tarball that matches any of them passes. `sofi_types::integrity::Algorithm` is public, `Integrity` has `algorithm` and `digests`.
- `sofi remove`, `sofi prune` and `sofi audit` search from the `dependencies` of the path libraries too, as `add`, `update` and `why` do: a pin only a path library needs is no longer dropped, and its advisories are reported. `Resolvable` is no longer implemented for `Config` or `(Config, T)`.
- A slot or attribute name with `{` or `}` is an `InvalidName` and gets no member, and the dioxus backend doubles braces in the slot name it writes into `rsx!`: a manifest could name a slot `{std::process::abort()}`, which `rsx!` compiled as code into the user's app.
- Manifest descriptions become inert rustdoc: a fenced code block gets the info string `text` (it was a doctest that `cargo test` compiled and ran), indentation is capped at three columns, and `<`, `&` and `[` are escaped outside code spans, so no HTML survives and no intra-doc link resolves; names, types and defaults that the generated notes quote are one line with no backtick. Generated docs of real manifests change: `[x](https://…)` links stay, other brackets show as text.
- `sofi update` with a config file that is not there fails, as `remove` and `prune` do, in place of saying `everything is current`.
- `sofi init` passes `sofi add` only the flags it was given: a script package is added (and says how to vendor it) in place of failing with `drop --backend and --output`, and a re-run over an entry keeps its `backend` and `output`.
- `sofi init <name>` takes a bare name that is a library folder beside the config file as that folder, as `sofi add` does, so `--build-rs` works with it and the entry is keyed by its package.json name.
- An empty array or `Vec` given to a named-slot setter leaves the slot unset (`None`) in place of `Some("")`; `IntoSlotted::into_slotted` returns an `Option`.
- An element that already has a `slot` attribute renders one `slot` when it goes into a named slot: the slot's name replaces it. The `Slottable` trait gains `clear_slot`.
- A glob with an upper-case letter (`--only SL-*`) fails with `did you mean "sl-*"?` again, as `GlobProblem::UpperCase`; `GlobProblem` is no longer `Copy`.
- `sofi init --build-rs` over an existing entry drops its `output` and the keys that need one, so the entry reads as a build-script library.
- `docs/reference/cli.md` no longer prints a value name (`<QUIET>`) after a flag that takes no value.
- `docs/reference/cli.md` shows the option group headings of `--help`; the `sofi init` summary says what it does.
- Element modules of the `modules` and `features` layouts are named like fields: a tag such as `type-` gets `r#type` in place of a panic, `mod-` gets `mod_`, and two tags that snake-case alike (`a-b-c`, `abc-`) get `abc` and `abc_2` in place of one lost file and a double `pub mod`.
- `--layout features` works for the leptos and dioxus backends in place of `cannot put elements behind features as an item names them`: each component of `components` is behind the feature of its element, and the imports and helpers of that module behind any feature.

#### Added
- The config is read from the `[package.metadata.sofi]` table of the `Cargo.toml` beside `sofi.toml` when it has one (same keys; both present is an error naming both files), by every command that reads it and by the build-script API. `add`, `init`, `remove`, `update` and `prune` edit that table in place, leaving every byte outside it as it was; `sofi init` makes no `sofi.toml` beside a `Cargo.toml` that has the table. A `Cargo.toml` that is not TOML is an error naming it (`file::Error::NotToml`) rather than a missing table.
- Script dependencies: `sofi add` of a package without `customElements` (htmx, Alpine) writes a bare `name = "^range"` entry with no `output`, pins it for `sofi vendor` and generates no Rust; `sofi gen` and `gen --check` skip such entries, and `--backend` or `--output` on one is an error.
- How-to page `docs/how-to/use-a-library-bundle.md`: load a library through its own bundle or autoloader instead of the import map.
- `sofi remove <name>` deletes a `[dependencies]` entry and the pins nothing needs any more (`- name version` per pin dropped), keeping the rest of `sofi.toml`; the generated file is left alone and named. `sofi update [<name>...]` moves pins to the newest versions their ranges allow (never rewriting a range), prints `~ name old -> new` per pin moved and the element changes `sofi diff` would print for the dependencies that moved.
- Added: `sofi add <name>[@range] [--backend B] [--output PATH] [--registry URL]` resolves a library from an npm registry with its whole tree, fetches it, writes the `[dependencies]` entry (`^<version>` unless a range is given) and replaces `[pins]`, keeping the rest of `sofi.toml` as written, and prints `+ name version` or `~ name old -> new` per changed pin; `--registry` appends the `@scope:registry=` line to `.npmrc`.
- Added: `sofi add <dir>` (an argument starting with `.`, `/` or `~`, or an existing directory beside the config file) writes a path dependency named by the directory's package.json, re-resolves the registry entries with the library's dependencies, fetches the pinned packages and prints `+ name (path dir)`.
- Added: registry dependencies in `sofi.toml` (`"@acme/ui" = { version = "^1.2.0", output = "src/ui.rs" }`) read from `[pins]`: `sofi fetch` downloads each pinned package missing from the cache and verifies it against the pin's integrity, `sofi gen` reads the cached package and the pinned versions of its dependencies without the network, and `sofi vendor` copies them. Plain `http://` is accepted for `127.0.0.1` and `localhost` only.
- Added: registries and tokens from `.npmrc` (project, then `~/.npmrc`): `registry=`, `@scope:registry=` and `//host/:_authToken=` with `${VAR}`; a package goes to its scope's registry, a token only to its own host, and a refused request or an unknown private scope prints the line to add.
- Added: every generated module exposes `IMPORT_MAP` (JSON) and, with scripts, `importmap()` (the `<script type="importmap">` tag; maud: `importmap_markup()`). The map is computed at generation time from the library's `package-lock.json`, the cached `package.json` files and the library's own `exports`; `ImportBase` (`Elements::import_base`) sets the URL prefix of the vendored packages (default `/vendor`); there is no CDN mode.
- Added: `sofi fetch` downloads the packages of a library's `package-lock.json` into the cache (`$XDG_CACHE_HOME/sofi`, else `~/.cache/sofi`), verifying each tarball's integrity hash; it is the only command that uses the network.
- `?` is a one-character wildcard in `only` and `except` globs (tag globs are matched with `wildmatch`); `rename` patterns reject it with the new `RenameProblem::QuestionMark`.
- New `Diagnostic::InvalidPackageJson { path, problem }`: a package.json that is not valid JSON is reported instead of silently ignored; package.json is parsed once.
- Workspace lints forbid `unsafe_code`; `deny.toml` checks advisories, licenses and sources, and `cargo deny check` runs in `just gate` and CI.
- An element whose manifest declares no slots gets the default slot: `children` field and setter (`MdFilledButton::new().children("Save")`), and the linter accepts `slot=""` under it.
- `Diagnostic::UnusedGlob { glob, closest }` reports an `only` or `except` glob that matches no tag of the manifest, with the manifest tag within edit distance 2 of the glob without its `*`s as a suggestion: `tag glob "sl-buton" matches no tag; did you mean "sl-button"?`.
- `diff(&old, &new)` compares two `Generated` modules, `Linter::new(&generated).check(source, syntax)` lints markup against one and `EditorData::from(&generated)` gives its editor metadata; they replace the JSON-string `diff`, `lint` and `editor_data`.
- Ports `sofi-maud`, `sofi-leptos` and `sofi-dioxus` export `Elements`, `build`, `Errors` and `Codegen`; a build script needs only the port as a build-dependency.
- `Elements::only` and `Elements::except` take tag globs, `Elements::rename(from, to)` renames tags (the first matching rule wins, patterns hold zero or one `*`), `Elements::types` sets the `.d.ts` directory.
- `Codegen::file`, `Codegen::modules` and `Codegen::features` place a module; `Codegen::run` writes under `OUT_DIR` (split modules linked with `include!`), `Codegen::write_to` under a directory, `Codegen::check` writes nothing; each returns the `Effect`s (`Write`, `Remove`, `Keep`, `Warn`, `Features`).
- A file that sofi did not generate is never overwritten.
- `Errors` holds every problem of a plan at once (bad glob, bad rename, placement, missing manifest), each naming its manifest; nothing is written when any failed.
- `Error` and `Diagnostic` are `#[non_exhaustive]`; new `Error::DuplicateBody`, `Error::PlaceholderInText` and `Error::UnmatchedPlaceholder`.
- Dioxus components take each named slot as an `Option<Element>` prop (`SlButton { prefix: rsx! { "icon" }, "Go" }`), rendered into `<span slot="prefix" style="display:contents">` after `children`; a slot named like another prop gets the `_slot` suffix, as in leptos.
- Every element struct converts into `Html`; `Html` collects from an iterator or an array of parts, concatenated in order (`SlButton::new().children([Html::from("Inbox "), badge.into()])`); a marker trait `Renders` backs the blanket `From`.
- `sofi.toml` keys are documented in `sofi gen --help` and `docs/reference/sofi-toml.md`.
- `sofi gen --check` lists each file to be written or removed.

#### Changed
- `sofi vendor` names a pin the cache lacks as `lit 3.3.1 is not in the cache` with `help: run sofi fetch` on its own line; a library whose package.json is missing or unreadable says so as `does not exist` or with a `cause:` line.
- `sofi add`, `remove`, `update`, `fetch`, `vendor` and `init` print errors as `sofi gen` does: a file they cannot read or write says why on a `cause:` line (`is a directory`, `permission denied`), `help:` is indented under the error, and a message of several lines keeps one `error:` with its further lines aligned under it.
- `sofi gen` prints each error as `sofi diff` and `sofi lint` do, with a `cause:` line per underlying error; the texts of `sofi_codegen` errors no longer repeat their cause, which is in the `source()` chain.
- `sofi diff` and `sofi lint` print each error as its own block: an `error:` line, a `cause:` line per underlying error and a `help:` line when there is a next step; their JSON error objects gain `causes` (a list) and `help` (text or null), and `message` stays the first line.
- The notes of `sofi remove` and `sofi update` that embed an error print it as a warning block: `warning: cannot prune the pins` with a `cause:` line and `help: run sofi update` (it was `pins not pruned: <error>; run sofi update`), and `warning: cannot compare the elements of <name>` with the reason as its cause (it was `<name>: elements not compared: <reason>`).
- A registry failure of a package comes under `error: cannot look up <name>`, with the failure as the cause; a changed tarball says `the registry changed the tarball of <name> <version>`, with `help: check the new tarball, then rerun with --accept-tarball-change`; the reason `sofi update` gives for not comparing elements is one fact per cause (`lit 3.3.1 is not in the cache` with `help: run sofi fetch`, `lit 3.3.1 has no customElements`); `sofi gen` warns as `warning: in <manifest>, <note>` and `warning: <path> is not generated by sofi so it is kept` (they were `warning: <manifest>: <note>` and `warning: <path>: not generated by sofi, kept`); the registry URL prompt of `sofi init` rejects a URL with the text of the matching error (`<url> is not an https URL`).
- `sofi add`, `update`, `remove` and `fetch` stop on a broken `sofi.toml` entry (neither or both of `path` and `version`, or a `version` that is not an npm range) instead of skipping it, and the problem names the entry.
- Breaking: a registry URL must be `https://`; plain `http://` is accepted only for `localhost`, `127.0.0.1` and `[::1]`, as for tarballs, because the token and the packument (with the integrity that gets pinned) would travel unencrypted. `sofi vendor` refuses a library whose package.json name or version is not a valid one, fails on a source file it cannot read, and URL errors no longer print a user name or password.
- Help and errors follow `gh`: `sofi --help` groups the commands by job (get a library, generate, ship, check) with examples and a link to the docs; every command has a one-line summary, grouped flags with defaults, and `$ sofi ...` examples; errors print `error: <message>` and `help: <next step>` (they were `sofi: <message>`), warnings `warning: <message>`. `sofi gen --help` names the `version` key and the `?` glob. A `sofi.toml` without `[dependencies]`, an entry with neither or both of `path` and `version`, a TOML error (now with its line) and an invalid `--registry` URL say what to do.
- Breaking, all backends: a named-slot setter takes a generated element, not free content: `SlCard::new().footer(SlButton::new())` renders `<sl-button slot="footer"></sl-button>` (the element carries `slot` on its root tag, no wrapper, so `::slotted(sl-button)` and `assignedElements()` see it). Free content moves to the new `<slot>_markup` setter (`footer_markup("Total")`), which keeps the `<span slot="footer" style="display:contents">` wrapper; the field holds a generated `Slotted` (`Element` or `Markup`). Leptos and dioxus have no setters: their struct field holds the same `Slotted` (`icon.in_slot("prefix")` or `Slotted::Markup("+".into())`), and their components take the element in the `prefix` prop unwrapped, with the slot given by the caller (leptos `attr:slot="prefix"`, dioxus the new `slot` prop), and free content in a new `prefix_markup` prop, which keeps the span.
- `sofi_codegen::Cache` (`Cache::new`, `Cache::user`, `Cache::package`) and `PackageDir` (`verified`, `install`) replace the hidden `cache_root`, `package_dir`, `is_verified` and `INTEGRITY_FILE`; `Elements::cache` takes a `Cache`.
- `Elements::pins` is documented and takes `sofi_codegen::Pin` values instead of `(name, version, integrity)` tuples.
- `Effect::Input { file }` and `Generated::read_files` hold `sofi_codegen::Input`: a file of the project relative to the manifest's directory as the manifest path was given, a file of a cached package as `Input::Cached { name, version }`, never an absolute home or cache path. `Diagnostic::InvalidPackageJson` names a package.json above the manifest the same way. A build script no longer reruns on cached files, which do not change under their version.
- The `typed Unknown` warning no longer names readonly properties, which markup cannot set.
- A `[pins]` entry whose name, version or integrity (sha512) does not parse is an error of `sofi.toml` for `sofi gen`, `fetch` and `vendor`, instead of failing later at that package.
- `sofi update <name>` moves a pin outside the named trees when it no longer fits, and prints it with `~`, instead of failing with a conflict.
- `sofi add` moves only the pins that cannot agree with the new package; it used to move every pin when one could not.
- `sofi init --build-rs` stops when the library's package.json has no `customElements`, instead of naming `custom-elements.json` in the generated `build.rs`.
- `sofi init` checks `--output` and `--registry` before it asks anything, and fills nothing until `sofi add` has everything it needs.
- `sofi add` writes `sofi.toml`, then `.npmrc`, only once the resolution and the downloads succeeded; `--registry` appended its line to `.npmrc` first, even when the run failed, and now refuses a value that is not an http(s) URL before anything else.
- `sofi add <name>` takes a directory beside the config file as a library only when it has a `package.json`; a directory without one no longer hides the registry package of that name.
- `sofi fetch --manifest` refuses a lock whose tarball URL is not https (or http to this machine) before it installs anything; it used to fail only on reaching that package, and not when it was cached.
- A registry URL in `.npmrc` or a tarball URL with a user name or password is refused; a release whose tarball is not https (or http to this machine) or has no sha512 integrity is skipped, so resolution tries another version.
- Breaking: `Element::name: String` is now `Element::manifest_tag: TagName`.
- Breaking: `Module::as_str` is no longer public.
- Named types resolve the library's own name through the same package.json the import map uses (next to the manifest, or the nearest above whose `customElements` names it), and the import map reads the same lock as the types (nearest above the types, else above the manifest).
- Breaking: `Generated::code` is gone; `Generated` is `Display`, so `to_string()` gives the module.
- Breaking: `Helper` has the variants `WriteGlobals`, `WriteEscaped` and `JsNumber`; a backend that calls `js_number` or `write_escaped` reports it in `BackendOutput::helpers`, since core no longer scans the code for helper names.
- `obeys_name_law::<B>()` checks law 1 of `Backend` (`NAME` is non-empty `[a-z]+`); the maud, leptos and dioxus crates test it, and a third-party backend can too.
- A build script that cannot print its `cargo::` lines fails with the new `Error::Stdout`, not `Error::Write` with the path `<stdout>`.
- Breaking: generated code no longer carries `#[allow]` or `#[expect]` (`dead_code`, `unused_imports`, `unused_macros`, `deprecated`, `clippy::enum_variant_names`). A crate that uses only some elements writes `#[allow(dead_code)] mod ui_kit;` itself, or generates with `--layout features`; a manifest with deprecated items needs `deprecated` allowed the same way.
- Breaking: `sofi assets` is now `sofi vendor`, with the same arguments; change the command in scripts and CI.
- Breaking: `script_tags` and `script_markup` no longer take a base; they write `<script type="module">import "<specifier>";</script>` and the page's import map resolves it.
- Breaking: `sofi gen --watch` is removed; use `build.rs` or a file watcher (see "Regenerate on change" in the readme).
- Breaking: `sofi-cli` is now the crate `sofi` (binary + library facade with features `maud`, `leptos`, `dioxus`, `cli`).
- Breaking: new `Error::NoElements { manifest }`: a manifest that declares no custom element says `nothing to generate: "custom-elements.json" declares no custom element` instead of blaming `only` and `except`.
- Breaking: new `Error::NothingSelected { manifest, hint }`: `only` and `except` that keep no element are an error (`nothing to generate: no element of "custom-elements.json" is left after only and except`), not an empty module; with a typo in a glob the text ends `; did you mean "sl-button"?` (`hint` field). `diff` accepts `None` for a module without elements, which `sofi diff` uses for a side with only that error.
- Breaking: `Error::RenamedTag { tag, from, to, renamed }` names the rule: `renaming <sl-button> with "sl-*" = "Acme-*" gives "Acme-button", which is not a custom element name`.
- Breaking: `Error::Glob` has a `suggestion` field: an upper-case glob whose lower-case form matches a tag says `; did you mean "sl-button"?`; `Error::Placement` quotes the path.
- Breaking: `Unsupported` is `#[non_exhaustive]`.
- Breaking (JSON too): `Diagnostic::Unresolved { tag, names }` comes once per element and names the attributes and properties typed `Unknown` (`<sl-x> a, b typed Unknown`) instead of one total `count`.
- Breaking: `Diagnostic::Unsupported` and `Diagnostic::UnknownDependency` carry `TagName` tags; new `Diagnostic::InvalidDependency` reports a manifest dependency that is no custom element name, which used to be skipped silently.
- Breaking: `Linter` has no lifetime parameter; it owns what it checks with.
- Breaking: `Builder` is gone; a build script describes elements with `Elements` and places them with `Codegen`, or calls `build(manifest)` for the defaults.
- Breaking: `Codegen::inputs` is gone; a successful run returns the files it read as `Effect::Input { path }` (manifests, package.json, `.d.ts` files, each once), `Codegen::run` prints its `cargo::rerun-if-changed=` lines from them (and from the manifests of a run that failed), and `Effect` is `#[non_exhaustive]`.
- Breaking: backends are `Html`, `Maud`, `Leptos` and `Dioxus` (`HtmlBackend`, `MaudBackend`, `LeptosBackend`, `DioxusBackend` are gone); `Backend` describes its profile with associated consts and requires `Debug` and `Send`.
- Breaking: `Backend::diagnostics` is `Backend::unsupported(&self, &Element) -> Vec<Unsupported>`; core adds the tag and backend name; `Unsupported` is at the crate root.
- Breaking: `BackendKind` is gone; IR enums are no longer `#[non_exhaustive]`.
- Breaking: `LayoutSupport`, `Backend::layouts` and `Error::SplitBackend` are gone: every backend supports every layout. Leptos and dioxus work with `Codegen::modules`, `Codegen::features` and `--layout modules`; each file gets the formatted `view!` and `rsx!` bodies of its components.
- Breaking: names of non-ASCII tags, attributes and values come from `deunicode` (`Ёлка` is `Iolka`, `中` is `Zhong`, was `Elka` and `U4e2d`); regenerate and rename uses.
- Breaking: `sofi diff --format json` lines are `{"kind":"change","impact":"breaking"|"additive","tag","change"}`; `kind` used to hold the impact.
- Breaking: `--backend core` and `backend = "core"` are `html`.
- Breaking, `sofi gen`: `--only`, `--except` and `--rename 'sl-*=acme-*'` (repeatable) replace `--tags`, `--exclude-tags`, `--tag-prefix-from`, `--tag-prefix-to` and `--tag-suffix`; `sofi diff` takes `--only` and `--except`.
- Breaking, `sofi lint`: `--rename 'sl-*=acme-*'` (repeatable) replaces `--tag-prefix-from`, `--tag-prefix-to` and `--tag-suffix`.
- Breaking, `sofi gen`: `--layout file|modules|features` replaces `--split` and `--features`; `--print-features` needs the `features` layout, in `sofi.toml` mode for every entry.
- Breaking, `sofi.toml`: keys `only`, `except`, `rename` (a list of `"from=to"`) and `layout` replace `tags`, `exclude_tags`, `tag_prefix_from`, `tag_prefix_to`, `tag_suffix`, `split` and `features`.
- Breaking, `--format json` lines: `{"kind":"write","path":..,"diff":..}`, `{"kind":"remove","path":..}`, `{"kind":"keep","path":..}`, `{"kind":"warn","manifest":..,"diagnostic":{..}}`, `{"kind":"error","message":..}`; `skipped_name` and `invalid_tag` are one `unsupported` diagnostic with `backend`, `tag` and `what`; an invalid package.json is diagnostic `invalid_package_json`.
- Breaking: exit status of every subcommand is 0 clean, 1 drift under `--check`, a breaking change or a lint finding, 2 error (was 1).
- Breaking: `--package DIR` is `--types DIR` in `sofi gen`, `sofi diff` and `sofi lint`, and the `sofi.toml` key `package` is `types`; `sofi diff` and `sofi lint` default to `types` in the package.json next to the manifest, like `sofi gen`.
- Breaking: `TagName` is the HTML standard's valid custom element name (a lowercase ASCII letter, then lowercase ASCII letters, digits, `-`, `.`, `_` and the non-ASCII PCENChar letters, with a `-`; no other ASCII punctuation); a manifest tag with quotes, braces, `!` or comment markers (`x-{include_str!("/etc/passwd")}`) used to be spliced as text into the `view!` and `rsx!` bodies, so a hostile manifest could run `include_str!` or `env!` in the build that compiles the output. Such a tag is now an `InvalidTag` diagnostic and gets no component; tag globs and rename results follow the same grammar.
- Breaking: `sofi_codegen::backend::leptos_markup` and `dioxus_markup` are gone; `sofi-leptos` and `sofi-dioxus` print their own `view!` and `rsx!` bodies with the new `backend::markup_expr` and `backend::indent_lines`, and carry names through items with the new `Names::thread`.
- Breaking: `sofi_codegen::generate(json, source, package)` and `generate_with(json, source, &options)` → `Elements::new(path).types(dir).generate()?` (`Generated` displays as the code; `Generated::diagnostics()` and `read_files` as before)

- `sofi_codegen::builder(m).backend(HtmlBackend).write()` → `sofi_codegen::html::build(m)?` or `Codegen::file("elements.rs", html::Elements::new(m)).run()?`
- `sofi_maud::builder(m)..` → `sofi_maud::build(m)?` or `sofi_maud::Codegen::file(.., sofi_maud::Elements::new(m)).run()?` (same for leptos and dioxus)
- `Builder::tags(g)` / `exclude_tags(g)` → `Elements::only(g)` / `Elements::except(g)`
- `Builder::tag_prefix(from, to)` / `tag_suffix` → `Elements::rename("from*", "to*")`
- `Builder::split()` → `Codegen::modules(..)`; features → `Codegen::features(..)`
- `HtmlBackend` / `MaudBackend` / `LeptosBackend` / `DioxusBackend` → `Html` / `Maud` / `Leptos` / `Dioxus`
- `--tags` / `--exclude-tags` → `--only` / `--except`; `--tag-prefix-from a --tag-prefix-to b` → `--rename 'a*=b*'`
- `--split` / `--features` → `--layout modules` / `--layout features`
- `backend = "core"` → `backend = "html"`
- `--package` → `--types`; `package =` → `types =` in `sofi.toml`
- `Options` (`tags`, `exclude_tags`, `tag_prefix_*`, `tag_suffix`, `package`, `backend`, `package_json`) → `Elements::only`, `except`, `rename`, `types` and the `Elements` type of the backend; package.json is read next to the manifest
- `Split` and `Generated::files` / `Generated::features` → `Codegen::modules(..)` / `Codegen::features(..)`; `Codegen::check` returns the files and `FeatureTable`
- `sofi_codegen::lint(json, package, &options, source, syntax)` → `Linter::new(&generated).check(source, syntax)`
- `sofi_codegen::editor_data(json, package, &options)` → `EditorData::from(&generated)`
- `sofi_codegen::type_coverage(json, package)` and `TypeCoverage` → the `Diagnostic::Unresolved` entries of `Elements::generate()?.diagnostics()`
- `sofi_codegen::check_html(json, html)` and the `test-util` feature → `Linter::new(&generated).check(html, Syntax::Html)`

- Changed: `sofi init` no longer scans `node_modules`; it asks (through clacky) what to add, a registry package or a library folder, then the backend, the output and whether `build.rs` regenerates the code or the file is committed, and runs `sofi add`. Flags (`[SPEC] --backend --output --registry --build-rs|--commit`) answer the questions, and without a terminal the rest takes defaults. An existing `sofi.toml` is added to, not refused.
- Changed: a path dependency's own dependencies come from `[pins]`, not from its `package-lock.json`: `sofi add` resolves the `dependencies` and `peerDependencies` of every path library together with the registry entries (a conflict names both askers), `sofi fetch` and `sofi vendor` use the pins, `sofi gen` reads the pinned packages from the cache and says to run `sofi add` or `sofi fetch` when a library's dependency is not pinned; a library without a `package-lock.json` works. The lock is still read for a manifest given as a flag.
- Changed: `sofi.toml` lists `[dependencies]` keyed by the npm package name (`"@acme/ui" = { path = "../ui", backend = "maud", output = "src/ui.rs" }`) instead of `[[gen]]` tables with `manifests`; the manifest is the `customElements` of the library's package.json, and `sofi init` writes the new form. Registry versions are not supported yet.
- Changed: renamed public types, no aliases: `plan::Shape` to `Layout` (CLI `LayoutArg` too), model `Shape`, `Member`, `Kind`, `AttrType` to `JsonShape`, `UnionMember`, `AttributeKind`, `AttributeType`, `AttributeKind::Host` and `Detail::Host` to `JsOnly`, `AttributeKind::Named` to `Alias`, `EditorData`, `EditorElement`, `EditorName` to `CustomData`, `CustomDataElement`, `CustomDataName`.
- Changed: `.d.ts` specifiers are resolved by sofi itself, not by `oxc_resolver`: relative files, the library's own name through its `exports` map, and the packages the library's `package-lock.json` names, read from the cache (there is no `node_modules` lookup).
- Named types and enums are read from `.d.ts` files with `swc_ecma_parser` instead of `oxc_parser` (`model.rs` still uses oxc for now).
- TypeScript is parsed with swc instead of oxc; the minimum Rust version is 1.88 (`just msrv` checks it).
- Edit distance for did-you-mean suggestions comes from `strsim` instead of a hand-written Levenshtein.
- Split `mod.rs` re-exports carry `#[allow(unused_imports)]`, so a modules layout passes `deny(warnings)`; `Codegen::run` prints the `[features]` table to add to Cargo.toml as `cargo::warning=` lines.
- A rename of a dependency that a backend without scripts (leptos, dioxus) does not emit is a `UnusedRename` warning, no longer a `RenamedTag` error.
- Generated enums (`Tag`, the `*Event` enums) also allow `clippy::enum_variant_names`, so a crate under `cargo clippy -- -D warnings` stays clean; variants keep the manifest's names (decision 0003).
- Every top-level generated item carries `#[allow(dead_code, clippy::allow_attributes, reason = "a crate may use only some of the elements")]`, so a binary crate that includes a generated file and uses some elements builds warning-free without `mod x { #![allow(dead_code)] include!(..) }` (decision 0003).
- Html and maud element structs have `new()` and one setter per field; leptos and dioxus structs have neither (`Backend::SETTERS`, `Setters::Omitted`), so their generated files shrink by about 3.8k lines each for shoelace.
- Dioxus: slot fields keep their plain name when a property has the same name (were `*_slot`).
- `sofi diff` and `sofi lint` print their errors as `{"kind":"error","message":…}` lines on stderr with `--format json`, as `sofi gen` does.
- `sofi lint --format json` lines start with `"kind":"finding"`, so every JSON line the CLI prints has a `kind`.
- `sofi gen` reports every problem together and writes nothing when any failed; `sofi.toml` problems name the entry (`sofi.toml [[gen]] #2: ..`) and say `output` and `layout`.

#### Fixed
- `sofi gen` with `-o` and manifests draws its warnings, drift and kept files with the same code as `sofi gen` from the config file (`sofi_core::exchange::Run::report`), so both print the same.
- `sofi gen` names the module directory, not the file in it, in the error of an existing file that sofi did not write.
- `sofi gen` generates a job with several manifests once, not once more per manifest to tell their warnings apart; `Codegen::output_by_manifest` returns the warnings with their manifests.
- An edit of a `Cargo.toml` whose `package`, `package.metadata` or `package.metadata.sofi` is a value names that key and the file (`config::Error::MetadataNotATable`) instead of saying `[dependencies]` is not a table.
- `sofi add` and `update` write a new `[package.metadata.sofi.pins]` table right after `[package.metadata.sofi.dependencies]` in a `Cargo.toml`, not after the tables that follow it.
- The import map lists a package's bare name only when its entry file is in the package, so it no longer points at a missing `index.js`; a package with nothing a browser loads but its package.json (`@types/react`) gets no entry, and one with no entry point (`@material/web`) gets its `name/` prefix.
- `sofi vendor` copies a package that has no `exports`, `module`, `main` or `index.js` but has JavaScript files, such as `@material/web`, whose files are imported by path; it skips only a package with nothing a browser loads but its package.json.
- A package name is checked by npm's rules (at most 214 characters, URL-safe characters, no leading `.` or `_`), so `Bad Name` is refused while old names such as `JSONStream` still parse.
- `sofi add`, `update` and `remove` refuse a `[pins]` entry whose version or integrity does not parse (for example a legacy `sha1-` integrity) instead of dropping it from the rewritten file; a library `package.json` that is not valid JSON is an error naming the file, not "no dependencies" that prunes pins; re-adding a library whose new version has no `customElements` while its entry has `output` is an error with a `help:` line, not a script entry that `sofi gen` then rejects.
- A package with no JavaScript (`@types/*`, `types`-only) gets no import map entry and is not copied by `sofi vendor`, which prints `skipped N type-only packages` once; the pin stays.
- `sofi vendor` asks for all the files it copies in one request (`exchange::Request::Reads`), not one per round, so planning no longer grows with the square of the number of files: the planning of Shoelace dropped from about 12 s to 0.2 s.
- A package directory of the cache that cannot be read is an error naming it (`cannot read <dir>`) when the build-script API builds the import map, not a package with no files.
- An `exports` target with a percent-encoded `node_modules` segment, a `%2F` or a `%5C` is refused, as Node does.
- A class whose parent uses a mixin now has that mixin's members, not only those of its own mixins.
- Generated impls that use a deprecated element, attribute or name carry `#[allow(deprecated)]`, so a crate warns only where its own code uses the deprecated item.
- The browser demo server sends each vendored file with the content type of its extension, so Chrome loads the library's CSS.
- The dioxus and leptos `components` module imports `super::*` only when a component uses a type or helper of the parent module, so a manifest without typed props no longer gets an `unused_imports` warning.
- Fixed: the version resolver (`sofi add`, `update`, `remove`) backtracks: when the newest version of a package asks a range that a sibling's range rules out, it tries older versions instead of failing with a conflict that a valid set of versions avoids. A conflict still names every range asked for the package that failed deepest.
- Fixed: the package.json above a manifest that its `customElements` names is found, and `.ts` module paths become the `.js` the package exports, so scripts load the built JavaScript.
- Fixed: a manifest path that starts with `..` (such as `../../fixtures/dist/custom-elements.json`) no longer turns its named types into `Unknown`.
- `sofi fetch` sends the `.npmrc` token of a tarball's host, so a library from a private registry downloads instead of failing with 401; a refused tarball prints the `.npmrc` line to add.
- An event typed `CustomEvent<Name>` with `Name` a type the library declares in a file other than the element's `.d.ts` (the usual case, as declaration files drop imports only the `@fires` tag uses) now gets a generated `Name` type as its detail instead of staying text; a name two files declare is not guessed.
- Attribute and slot names of a manifest that are empty or hold whitespace, control characters or `"'<>/=` are skipped with the new `Diagnostic::InvalidName { tag, name }`, and the generated `write_pairs` skips `data`/`aria`/`extra` pairs with such names, so neither can inject attributes into the markup.
- Manifest text can no longer inject cargo instructions: every diagnostic line a build script prints starts with `cargo::warning=` (text is split at `\n` and `\r`), diagnostics quote module paths and member names with `{:?}`, and the CLI drops control characters (ANSI/OSC) from text output.
- Type resolution stays inside the package: a `.d.ts` is read only when its canonical path (symlinks followed) is under the types directory, the manifest directory or the package cache, so a module `path` with `../`, a `package.json` `types` that leaves the manifest directory (ignored) and a `.d.ts` re-export outside the package read nothing; the elements are reported by the existing `Diagnostic::Unresolved`.
- Hostile manifests no longer blow up time or stack: `Names::fresh` is linear for repeated names, a bare `\r` in a description is a line break in the generated rustdoc instead of breaking the compile, and the superclass walk, the `.d.ts` import closure and the generated `module_imports` are iterative.
- `package.json` `exports` follows Node more closely: conditions are picked in the key order of the object, as the CLI already did and a library build now does too (sofi-codegen enables `serde_json/preserve_order`), a target that does not start with `./` or has a `.`, `..` or `node_modules` segment (also through a `*` match) is ignored, an exact key no longer falls back to patterns, a `null` condition or an empty array blocks the later conditions, a pattern key with two `*` matches nothing, a key without `*` keeps a literal `*` in its target, and equal prefixes prefer the longer key.
- `Codegen::run` prints nothing when `OUT_DIR` is not set.
- Html and maud: named slot content renders inside `<span slot="…" style="display:contents">` like leptos (`SlCard::new().footer("Total")` lost its slot and landed in the default slot).
- Fixed: the generated `js_number` prints what JS `String(n)` prints: `1e21` is `1e+21` (was `1e21`) and `-0.0` is `0` (was `-0`).
- An attribute named `default` gets the setter `default_2` (it shadowed `Default::default`, so `new()` failed to compile); the generated macro is `__sofi_globals!` and is `#[allow(unused_macros)]` in the features layout.
- `sofi lint --rename foo` (no `=`) is an error naming the rule and `FROM=TO`, as in `sofi gen`; it used to rename to an empty tag. A bad rule in `sofi.toml` is a config parse error.
- `sofi gen --watch` generates once per change (it generated twice) and prints `sofi: an input changed, generating again` (`{"kind":"regenerated"}` with `--format json`) before each rerun.
- `sofi gen` fails and writes nothing when two `sofi.toml` entries write the same output, or one writes inside the other's module directory; the error names both entries. One entry's code used to overwrite the other's.
- `sofi gen --vscode-data` and `--css-data` hold the elements of every `sofi.toml` entry (they held only the last one's) and create the file's directory.
- `sofi gen` without manifests fails on `-o`, `--types`, `--only`, `--except`, `--rename`, `--layout` and `--backend`, naming the flag; the config file's entries ignored them.
- `sofi diff --only` or `--except` that keeps no element of either manifest fails instead of reporting no change.
- The package cache holds what a lock or pin asked for: `sofi fetch` records the verified digest in `.sofi-integrity` beside the package, and `fetch`, `gen` and the dependency types count a cached `name@version` only when that digest is the integrity of the lock or pin, so a lock that installs other files under the same name and version can no longer poison other projects.
- `sofi fetch` reads the `.npmrc` beside the config file (or beside the lock with `--manifest`), as `sofi add` does, instead of the one in the current directory, so a private registry that works in `add` works in `fetch`.
- `sofi fetch` says "only sha512 integrity is supported" for a lock entry with only a `sha1-` integrity, instead of reporting a tarball that does not match.
- `.npmrc` token keys without a trailing slash (`//npm.acme.dev:_authToken`) only match their host: a request to `npm.acme.dev.evil.com` no longer gets the token.
- `sofi.toml` and `.npmrc` are written to a temporary file beside them and renamed, so Ctrl-C or a full disk no longer leaves a truncated file; `.npmrc` keeps its permissions.
- `sofi remove` works without the registry: it deletes the entry, keeps the pins and prints `pins not pruned: <error>; run sofi update`; so does any other failure after the config file is read (a library's package.json, `.npmrc`, a version conflict).
- `sofi add` keeps the pins of the other packages instead of moving them to the newest versions their ranges allow; it moves them only when the new package needs it.
- `sofi add` and `sofi update` stop with `registry changed the tarball of <name>@<version>` when a pinned version comes back with another integrity, instead of overwriting the pin; `--accept-tarball-change` pins the new integrity on purpose. `sofi remove` keeps the stored integrity.
- `sofi vendor` fails with "not in the cache; run `sofi fetch`" for a pin or lock entry the cache lacks or holds with another integrity; it printed `0 files written` and exited 0.
- `sofi vendor` into a directory inside a path library no longer copies its own output again on each run.
- The import map maps a module to the library only when its specifier is the library's name or `name/...`: a sibling such as `@acme/ui-icons/icon.js` of `@acme/ui` got a URL inside `@acme/ui` and loaded a 404.
- The import map reads a cached package.json only when the package holds the lock's integrity, and a build script reruns when the package-lock.json or a cached package.json it read changes, so a dependency bump no longer leaves `IMPORT_MAP` at the old version.
- A `customElements` field that leads outside its package (`/etc/hosts`, `../other@1/cem.json`) counts as missing in `sofi gen`, `init` and `update`, and `sofi update` compares elements only of cached packages that hold their pin's integrity.
- `sofi add lib` with no range takes the `latest` tag when it is a prerelease, as npm does, and writes `^<latest>`; a library that only publishes `1.0.0-rc.3` failed with "no version satisfies *".
- `sofi update` compares the elements of a moved pin with the dependency types of the `--cache` it was given, not the default cache.
- `sofi gen` into a directory names a manifest whose file stem is not UTF-8 as a problem ("rename it") instead of writing its module to `.rs`.

#### Changed
- `sofi init --build-rs` for a registry package stops with "run `sofi init <name> --commit`": the `build.rs` it wrote named this machine's cache and ignored the pins. For a library folder it no longer asks for an output path and prints the `include!(concat!(env!("OUT_DIR"), "/elements.rs"))` line. `--output` and `--build-rs` exclude each other.
- `sofi init` ends with the next commands: `sofi gen` (for a committed file) and `sofi vendor <dir>`.

#### Removed
- Removed: the hidden `sofi debug-resolve`; `sofi add` covers it.

#### Initial development interface

The earliest development revision exposed the following interfaces. The later migration notes above record their replacements.

- `sofi gen`: one Rust module per `custom-elements.json`, several manifests at once, `--tags`/`--exclude-tags` globs, `--check` with a unified diff per differing file, `--quiet`, and the `.d.ts` directory from `types` in package.json.
- Elements: a struct per element with attributes from members, superclasses and mixins, and a `Display` that writes the element's HTML.
- Types: literal, numeric and mixed unions as enums; arrays, readonly arrays, tuples with optional and rest elements, object types, `Record` and index signatures written as JSON; TS enums; named types resolved from the package's `.d.ts` files and from dependency packages and their dependencies; generic types instantiated with concrete arguments; `String`, `Number` and `Boolean` wrappers like the keywords.
- Properties: JS properties and host types listed in `PROPERTIES`.
- Events: typed details, `EVENTS` and event name enums, `CustomEvent` unions as a detail union, and `from_event` for flat object details in client backends.
- Style: slots, CSS parts, custom properties and custom states.
- Names: one registry names every type and field, transliterates non-ASCII names and reserves `XProps` and the Dioxus `key` prop.
- Backends: `--backend maud` adds `maud::Render`, `--backend dioxus` a component per element with `on_<event>` props and read-write properties set on mount, `--backend leptos` a module of leptos components.
- Diagnostics as data from `sofi_core::generate_with`; the CLI warns one line each, including unresolved types and function members dropped from object types.

##### Fixed
- Numbers are written like JS `String(n)`, including `NaN` and `Infinity`.
- Enum values stay raw and are escaped only in HTML output.
- Generated code keeps compiling on duplicate tags, attributes and slot names.
