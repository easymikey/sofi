# sofi

sofi turns the Custom Elements Manifest of a web component library into Rust: typed element structs, enums for literal unions, event details and, per backend, framework components. This glossary is the vocabulary of the CLI, `sofi.toml`, the error messages, the docs and Sofi’s Rust APIs.

## API stability

The public build-script API and the types named by its signatures are available through `sofi`. `sofi-types` is an implementation dependency pinned to the exact release version. Helpers in `sofi::__private` have no compatibility guarantee.

## Language

### The input

**Library**:
A web component package sofi generates code for: a package from a registry or a directory on disk, with a manifest. A config entry with an output tells Sofi to generate bindings for the library.
_Avoid_: component library, package (a package is any npm package, a library is the one being generated)

**Manifest**:
The `custom-elements.json` of a library, in the Custom Elements Manifest format: the elements it defines, their attributes, properties, events, slots, parts and CSS custom properties, and the modules that define them.
_Avoid_: CEM, custom-elements.json (as a term)

**Declaration file**:
A `.d.ts` file of the library or of one of its packages, read to resolve the named types the manifest's type texts mention.
_Avoid_: typings, type definitions

**Types directory**:
The directory the manifest's module paths map onto when looking for declaration files: `--types`, the `types` key, or `types` in the package.json next to the manifest, else the manifest's directory.

**Element**:
A custom element the manifest defines, under its tag; sofi generates one struct (and, per backend, one component) for it.
_Avoid_: component (in the manifest sense), web component

**Tag**:
The name of an element as a page writes it, such as `sl-button`: lower case, starting with a letter, with a `-`. Rust names derive from the manifest's tag even when the tag is renamed. The tag before renaming is the manifest tag.
_Avoid_: tag name, element name

**Attribute**:
A value an element takes in markup. Its type decides the Rust type of the struct field and whether it is a boolean attribute, a literal union or JSON.

**Property**:
A public JS field of an element without an attribute. Client backends set it; the server render ignores it.
_Avoid_: field (the Rust struct field), member

**Event**:
An event an element fires, with the type of its `detail`. A `CustomEvent<T>` whose `T` sofi models gets a typed detail.

**Event detail**:
What an event carries in `detail`, as a Rust type with `from_event`, when sofi models it.
_Avoid_: payload

**Slot**:
A named place for children inside an element; the default slot becomes the element's children.

**Part**:
A CSS shadow part the element exposes, styled as a pseudo-element.
_Avoid_: shadow part, CSS part

**CSS custom property**:
A `--name` custom property the element reads.
_Avoid_: CSS variable, CSS property

**Custom state**:
A CSS custom state the element exposes.

**Module** (JS):
The JavaScript file that defines a tag, as the manifest's path (`./components/button.js`) or as a page imports it, the specifier (`@acme/ui/components/button.js`).
_Avoid_: file, script

**Element dependency**:
A tag an element renders internally, so its module must load too. `script_tags` includes them. Not a package dependency.

**Global attributes**:
The attributes every HTML element has, which the generated structs and the linter accept on every element.

### The output

**Backend**:
What the generated code plugs into: `html` (plain markup strings, the default), `maud`, `leptos` or `dioxus`. Named by `--backend`, the `backend` key and the module header.
_Avoid_: port, target, framework

**Port**:
In the API and the crate docs, the implementation of a backend: the `Backend` trait and the modules `sofi::maud`, `sofi::leptos`, `sofi::dioxus`. Users meet only "backend".

**Generated module**:
The Rust code generated from one manifest. `Elements::generate` returns a `GeneratedModule`; its display form is the source text.
_Avoid_: output file, generated code (unless the code itself is meant)

**Layout**:
How the generated module is placed: `file` (one `.rs` file), `modules` (a directory with `mod.rs` and a file per element) or `features` (as `modules`, each element module behind a cargo feature named after its tag).
_Avoid_: mode, split

**Feature table**:
The `[features]` table for the Cargo.toml of a crate that includes a `features` layout; `--print-features` prints it.

**Output**:
Where a generated module goes: the `.rs` file, or the directory for `modules` and `features`, named by `-o`, `--output` or the `output` key.
_Avoid_: destination, target

**Elements** (API):
A description of what to generate from one manifest: the manifest path with `only`, `except`, `rename` and `types` settings. Building it reads nothing.

**Codegen**:
Where generated modules go: `Codegen::file`, `Codegen::modules` or `Codegen::features` place an `Elements` description under an output root. Codegens combine.

**Job**:
One generation of `sofi gen`: the manifests of the flags or of one dependency, with their selection, rename, backend and output, ready to become a plan.

**Output file plan**:
The result of comparing desired output with existing files. `reconcile` returns an `OutputFilePlan` listing the paths to write, remove and keep.

**Placement**:
The path of a plan under the output root; it must be non-empty, without `..` after normalizing it (`./` dropped), and overlap no other; paths that differ only in case overlap.

**Drift**:
Under `gen --check`, an output whose current content differs from the generated code; exit 1.

**Selection**:
The elements kept after `only` and `except`. Both take tag globs (`*` any run, `?` one character).
_Avoid_: filter

**Rename**:
A `FROM=TO` rule on tags with the same count of `*`; the first matching rule renames a tag, and two kept elements that end with one tag are an error. Rust names keep the original tag.

**Diagnostic**:
What went wrong without stopping generation: an unused glob, a type sofi does not model, an unknown element dependency. Printed as `⚠` lines or `warn` JSON lines.
_Avoid_: warning (the printed form of a diagnostic, not a different thing)

**Error**:
What stops a run: a bad glob, an invalid renamed tag, a malformed manifest, nothing selected. Every error of every manifest arrives together.

### Comparing and checking

**Change**:
One difference between two manifests as the generated Rust sees it, as `sofi diff` prints it.

**Magnitude**:
The size of a change: `major` (code using the old module may stop compiling or behave differently) or `minor` (new API only).
_Avoid_: impact, breaking/additive as labels

**Finding**:
One mistake `sofi lint` reports in markup: an unknown element, an unknown attribute, a bad literal value or an unknown slot.
_Avoid_: lint error, lint warning

**Custom data**:
The VS Code `html.customData` and `css.customData` JSON `sofi gen` can also write: elements, attributes with their literal values, CSS custom properties and parts.
_Avoid_: editor data, editor metadata

### Dependencies and the registry

**Config file**:
The file that declares a project’s dependencies and pins. Sofi reads `sofi.toml` or `[package.metadata.sofi]` in `Cargo.toml`. A project with both sources reports a config conflict.

**Dependency**:
An entry of `[dependencies]` in the config, keyed by the npm package name. An entry may be used for code generation, vendoring, or both.

**Registry dependency**:
A dependency whose library is a package of an npm registry (`version = "^1.2.0"`), read from the cache at its pin.

**Path dependency**:
A dependency whose library is a directory on disk (`path = "../ui"`), read through its package.json. Its own `dependencies` and `peerDependencies` join the resolution; its lock file is never read.

**Range**:
An npm semver range a registry dependency asks for, such as `^1.2.0`. `sofi add` writes `^` and the version it picked; `sofi update` never rewrites a range.
_Avoid_: version requirement, constraint

**Root**:
A dependency whose ranges start the resolution: every registry dependency and every path library.

**Tree**:
Every package the roots need, directly or through each other, at one version each.
_Avoid_: lock, dependency graph

**Resolution**:
The set of releases chosen for the dependency tree. The resolver tries a matching preferred version first, then the registry’s `latest` tag, then remaining releases from highest to lowest. It can revisit a choice when dependencies conflict.

**Preferred version**
A package version the resolver tries first. Existing pins supply these preferences during resolution.

**Packument**
The registry metadata for a single npm package. Sofi reads the available releases and the `latest` tag from it.

**Pin**:
An entry of `[pins]` in the config: the exact version and tarball integrity of one package of the resolved tree. Written by `sofi add`, `sofi remove` and `sofi update`, not by hand.
_Avoid_: lock entry

**Integrity**:
The `sha512-...` (or `sha256-`, `sha384-`) hash of a package's tarball, kept in its pin; `sofi fetch` refuses a tarball that does not match.
_Avoid_: checksum

**Cache**:
Where fetched packages live, `$XDG_CACHE_HOME/sofi` else `~/.cache/sofi`, a package at `npm/<algorithm>/<hex>/`, named by its tarball integrity. `sofi gen` reads dependency types from it and never uses the network.

**Input**:
A file a run read, as `CodegenOutput::inputs` holds it: a file of the project by its path relative to the manifest's directory as the manifest path was given, a file of a cached package by the package's name and version only.
_Avoid_: read file, source

**Registry**:
An npm registry a package comes from; `.npmrc` routes each package by scope.

**Scope**:
The `@scope` prefix of a package name; `@scope:registry=URL` in `.npmrc` routes a scope to a registry.

**Route**:
An `.npmrc` line that names the registry of packages: `registry=URL` for all, `@scope:registry=URL` for one scope. Routes are kept apart from tokens, which only the request to a registry sees.

**Token**:
The `_authToken` a registry needs, from `.npmrc` with `${VAR}` interpolation. A request takes the token whose key is the longest prefix of its URL, as npm does, so a tarball served under another path of the registry's host gets the token of its own key; a host without a key gets none, and a redirect carries none. sofi never writes or asks for a token.

**Origin**:
Where `sofi init` finds the library: a package from a registry, or a library in a folder.

**Use**:
How a project gets the generated code, chosen by `sofi init`: `build.rs` regenerates it, or the generated file is committed.

### Serving the JavaScript

**Vendor destination**:
The directory where `sofi vendor` places a package’s runtime files. Sofi reads the existing files there to plan the copy.

**Vendoring**:
Copying the JavaScript of the library and its dependencies from the cache into a directory the web server serves; `sofi vendor` does it. The copied files are vendored.
_Avoid_: bundling, publishing

**Import map**:
The `importmap` script a page needs so the browser turns bare specifiers into URLs of the vendored files; the generated module exposes it (`import_map()`, maud `import_map_markup()`).

**Import base**:
The URL prefix the import map serves packages from, `/vendor` by default.

**Script tags**:
The `<script type="module">` tags for the modules a set of tags needs, element dependencies included; `script_tags` writes them.

## Open questions

- "dependency" names two things: a `[dependencies]` entry (`docs/reference/sofi-toml.md:4`) and a tag an element renders internally (`crates/sofi/src/model.rs:36`, `Element::dependencies`; `readme.md:47` "dependencies included"). The glossary uses "dependency" for the package and "element dependency" for the tag.
- "module" names a JS module of the manifest (`crates/sofi/src/model.rs:50`) and the generated Rust module (`crates/sofi/src/lib.rs:23`, [the gen reference](cli.md#sofi-gen)). The glossary qualifies both.
- "config file" vs `sofi.toml`: flags and help say config file ([the options of `sofi gen`](cli.md#sofi-gen), `crates/sofi/src/bin/sofi/init.rs:42`), the docs page is titled `sofi.toml` (`docs/reference/sofi-toml.md:1`). The glossary defines config file as `sofi.toml`.
- "origin" and "use" (from `sofi init`) are glossary terms with no counterpart in the code or help text, which say "what to add" and "how the project uses it" ([`sofi init`](cli.md#sofi-init)). Kept as the earlier lane wrote them.
