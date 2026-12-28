# CLI

This page is generated from the clap definitions of `sofi`; `just cli-docs` writes it again and `sofi <command> --help` shows the same text. See [sofi.toml](sofi-toml.md) for `[dependencies]` keys, [exit codes and JSON output](errors.md) for command results, and [diagnostic codes](../diagnostics/index.md) for troubleshooting.

## `sofi`

Typed Rust from the Custom Elements Manifest of a web component library.

```text
Usage: sofi [OPTIONS] <COMMAND>
```

**Commands**

- [`sofi init`](#sofi-init): Put a library in the config file, and optionally write a build script
- [`sofi add`](#sofi-add): Add a library from an npm registry or a folder
- [`sofi new`](#sofi-new): Create an Axum, Maud and htmx app in a new directory
- [`sofi remove`](#sofi-remove): Remove a library and the pins nothing requests any more
- [`sofi update`](#sofi-update): Move the pinned versions to the newest the ranges allow
- [`sofi fetch`](#sofi-fetch): Download the pinned packages into the cache
- [`sofi why`](#sofi-why): Show which entries pull a package in
- [`sofi pins`](#sofi-pins): List the pinned versions of the config
- [`sofi prune`](#sofi-prune): Drop the pins no entry needs any more
- [`sofi gen`](#sofi-gen): Write Rust code for each custom-elements.json
- [`sofi diff`](#sofi-diff): Compare the elements of two manifests
- [`sofi build`](#sofi-build): Build bindings and bundled assets into Cargo's OUT_DIR
- [`sofi css`](#sofi-css): Write a content-hashed stylesheet from one local CSS file
- [`sofi sync`](#sofi-sync): Fetch packages, scan used components, vendor or bundle JS, and generate Rust bindings
- [`sofi vendor`](#sofi-vendor): Copy the JavaScript of the libraries into a directory a server serves
- [`sofi lint`](#sofi-lint): Find unknown custom elements in HTML and maud files
- [`sofi outdated`](#sofi-outdated): Show where each pin stands against the newest version
- [`sofi audit`](#sofi-audit): Show the advisories of the pinned packages
- [`sofi completions`](#sofi-completions): Print the completion script of a shell
- [`sofi man`](#sofi-man): Print the man page of sofi or of one command
- [`sofi explain`](#sofi-explain): Explain a diagnostic code or list all codes
- [`sofi registry`](#sofi-registry): Manage npm registry routes in the Sofi config

**Options**

- `--color <WHEN>`: Control color in human-readable output on stderr. In `auto` mode, use color only on a terminal when `CI` and `NO_COLOR` are unset and `TERM` is not `dumb`. Use `always` to override these checks. JSON output never uses color. Default: `auto`.
  - `auto`:
  - `always`:
  - `never`:
- `-q, --quiet`: Print warnings and results only
- `-v, --verbose`: Print every file read and every request made

```text
Examples:
  $ sofi add @acme/ui-kit --registry https://npm.acme.dev/
  $ sofi gen
  $ sofi vendor static/vendor

Run `sofi <command> --help` for the flags and examples of a command.
Completions and man pages: `sofi completions <shell>`, `sofi man [command]`.
Documentation: https://github.com/easymikey/sofi/blob/main/docs/reference/cli.md
```

## `sofi init`

Put a library in the config file, and optionally write a build script

Runs `sofi add` with the flags and defaults of init; it asks nothing, with a terminal or without one. The argument is a package from a registry or a library folder (a folder is checked like `sofi add` checks it). Use --backend to choose a backend. New configurations default to maud; existing configurations keep their settings and default to html.

Use --build-rs in a Cargo project to generate bindings and bundle used components under OUT_DIR on cargo build. Works with a library folder or a pinned registry package. Creates a missing default build.rs and enables sofi's build feature in [build-dependencies]. Existing scripts, custom paths and build = false get manual instructions instead of a new script. Include the configured [build].module (default ui.rs), place bundle_head_markup() once in the page head and serve the assets. Builds use the local cache; use sofi fetch on a new machine. --output and --build-rs exclude each other.

Without --build-rs, run sofi gen and sofi vendor or sofi sync for committed outputs. An existing sofi.toml is added to.

```text
Usage: sofi init [OPTIONS] <SPEC>
```

**Arguments**

- `<SPEC>`: `name`, `name@range` or a library folder

**Options**

- `--backend <BACKEND>`: What the generated code plugs into [default for new configs: maud]
  - `html`: Plain markup strings
  - `maud`: `maud::Render` impls
  - `dioxus`: A component per element
  - `leptos`: A module of leptos components
- `--output <PATH>`: A `.rs` file, or a directory [default: src/\<package name>.rs]
- `--registry <URL>`: Registry of a scoped package, for example `https://npm.acme.dev/`; writes a scope route under `[registries]` in the config file
- `--build-rs`: Let build.rs regenerate the code [default: commit the generated file]
- `--vendor <DIR>`: Configure `[vendor]` directory in `sofi.toml`
- `--config <PATH>`: The config file to write; created when missing Default: `sofi.toml`.

```text
Examples:
  $ sofi init @acme/ui-kit --backend maud --output src/ui.rs
  $ sofi init ../ui-kit --build-rs

Exit status: 0 done, 2 error.
```

## `sofi add`

Add a library from an npm registry or a folder

`sofi add <name>[@range]` resolves the library and everything it needs from the registries the Sofi config routes each package to, with the ranges of the other registry dependencies of sofi.toml and what its path libraries depend on kept satisfied, then fetches the packages into the cache. It writes the entry `"<name>" = { version, backend, output }` and replaces [pins] with the exact version and integrity of every package of the tree. A name with no range gets `^<version picked>`; a given range is written as given. The rest of the file, comments and formatting included, is kept, and a missing sofi.toml is created. The default output is src/\<package name without its scope>.rs.

Adding a name that is already in [dependencies] changes only the keys given as flags (and the range, when one is given) and resolves again. --registry writes a scope route under `[registries]` in the Sofi config file, creating it if needed; it needs a scoped name, and it never writes a token. A scope with a different registry set in the Sofi config rejects --registry. A registry that requires credentials prints the `SOFI_REGISTRY_*` / `SOFI_REGISTRIES_<NAME>_*` environment variables to set. When the registry serves a pinned version with another integrity than its pin, `sofi add` stops with `the registry changed the tarball of <name> <version>` and writes nothing; --accept-tarball-change pins the new integrity.

`sofi add <dir>`, where the argument starts with `.`, `/` or `~` or names an existing directory beside the config file, adds a path dependency: the key is the `name` of the directory's package.json, which must have a `customElements` field (an error naming the file otherwise, and nothing is written), and the entry is `"<name>" = { path = "<dir as given, relative to the config file>", backend, output }` with the same defaults and flags. Every root is resolved again so [pins] stays right: the ranges of the registry entries, and the `dependencies` and `peerDependencies` of the package.json of every path library, the new one included (`optionalDependencies` and `devDependencies` are skipped), as Deno resolves a path dependency through the project's pins. The pins of the whole tree are fetched into the cache. The library needs no package-lock.json, and none is read. Two roots that ask incompatible ranges of one package are an error naming both askers, such as `@acme/legacy@1.0.0` and `@sofi-fixtures/ui-kit@1.0.0 (path ../ui-kit)`. --registry with a directory is an error.

```text
Usage: sofi add [OPTIONS] <SPEC>
```

**Arguments**

- `<SPEC>`: `name` or `name@range` (`@scope/name@range` for a scoped package), or a library folder (starting with `.`, `/` or `~`, or an existing one beside the config file). No range keeps the entry's range, else `^` and the version picked is written

**Options**

- `--backend <BACKEND>`: What the generated code plugs into [default: the entry's, else html]
  - `html`: Plain markup strings
  - `maud`: `maud::Render` impls
  - `dioxus`: A component per element
  - `leptos`: A module of leptos components
- `-o, --output <PATH>`: A `.rs` file, or a directory [default: the entry's, else src/\<package name>.rs]
- `--registry <URL>`: Registry of a scoped package, for example `https://npm.acme.dev/`; writes a scope route under `[registries]` in the config file, never a token
- `--config <PATH>`: The config file to write; created when missing Default: `sofi.toml`.
- `--format <FORMAT>`: How changed pins are printed: `text`, or `json` for one object per line Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line
- `--accept-tarball-change`: Pin the new integrity of a version whose tarball the registry changed, instead of stopping

```text
Examples:
  $ sofi add @acme/ui-kit
  $ sofi add @acme/ui-kit@^1 --backend maud --output src/ui.rs
  $ sofi add @acme/ui-kit --registry https://npm.acme.dev/
  $ sofi add ../ui-kit
  $ sofi add lit --format json

A line is printed for each pin that is new (`+ lit 3.2.1`) or changed (`~ lit 3.1.0 -> 3.2.1`), and `+ <name> (path <dir>)` for a path dependency.
With --format json, stdout contains one object per changed pin. The kinds `added`, `repacked` and `pruned` have `name` and `version`. The kind `updated` has `name`, `from` and `to` with the old and new versions. When no pins change, stdout is empty. Progress and diagnostics go to stderr.
Exit status: 0 done, 2 error.
```

## `sofi new`

Create an Axum, Maud and htmx app in a new directory

```text
Usage: sofi new [OPTIONS] <NAME>
```

**Arguments**

- `<NAME>`: Name of the new Cargo package and directory

```text
Example: sofi new my-app
```

## `sofi remove`

Remove a library and the pins nothing requests any more

`sofi remove <name>` deletes the [dependencies] entry \<name>, resolves the roots that remain with every current pin held at its version, and replaces [pins]: packages nothing needs any more are dropped. The rest of the file, comments included, is kept. The generated Rust file is left alone: it is named (`src/ui.rs is no longer generated; delete it if unused`). Files vendored by `sofi vendor` are not touched either, because sofi does not record the directory. A name that is not in [dependencies] is an error listing the names the file has, and nothing is written.

When the registry cannot be reached, `sofi remove` still deletes the entry, keeps every pin with its stored integrity and prints the warning `cannot prune the pins` with the error as its cause and the help `run sofi update`.

```text
Usage: sofi remove [OPTIONS] <NAME>
```

**Arguments**

- `<NAME>`: The dependency, as `[dependencies]` names it, for example `@acme/ui-kit`

**Options**

- `--config <PATH>`: The config file to write Default: `sofi.toml`.
- `--format <FORMAT>`: How the results are printed: `text`, or `json` for one object per line Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line

```text
Examples:
  $ sofi remove @acme/ui-kit
  $ sofi remove @acme/ui-kit --format json

A line `- name version` is printed for each pin dropped. With --format json, stdout contains one `pruned` object with `name` and `version` per pin and an `unused_output` object with `path` when the entry had a generated file. Pruning warnings are JSON diagnostics on stderr with `kind` set to `warning`.
Exit status: 0 done, 2 error.
```

## `sofi update`

Move the pinned versions to the newest the ranges allow

`sofi update [<name>...]` resolves again within the ranges of [dependencies] and never rewrites a range, as `cargo update` does. The pins of the named packages and of everything their trees need are ignored, so those move to the newest versions the ranges allow; every other pin is held. With no name every pin is free. The packages that are new are fetched into the cache and [pins] is replaced.

It prints `~ <name> <old> -> <new>` for each pin that moved (`+` for a new pin, `-` for a dropped one), then, for each dependency whose own version moved, the element changes between its old and new manifest of the cache, as `sofi diff` prints them (`major <ui-button> attribute ...`, `minor <ui-card> element added`). When no pin moves it prints `everything is current` and writes nothing. A name that is neither a [dependencies] key nor a [pins] key is an error. Resolution errors keep their registry help line. A pinned version whose tarball the registry changed stops the update, as `sofi add` does, unless --accept-tarball-change is given.

```text
Usage: sofi update [OPTIONS] [NAMES]...
```

**Arguments**

- `[NAMES]...`: The packages to update, for example `@acme/ui-kit`; none updates every pin

**Options**

- `--config <PATH>`: The config file to write Default: `sofi.toml`.
- `--format <FORMAT>`: How pin and element changes are printed: `text`, or `json` for one object per line Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line
- `--accept-tarball-change`: Pin the new integrity of a version whose tarball the registry changed, instead of stopping

```text
Examples:
  $ sofi update
  $ sofi update @acme/ui-kit
  $ sofi update @acme/ui-kit --format json

With --format json, stdout contains the same pin records as `add`, followed by element records with `kind` set to `change` and the fields `package`, `magnitude`, `tag` and `change`. When no pins change, stdout is empty. Progress and diagnostics go to stderr.
Exit status: 0 done, 2 error.
```

## `sofi fetch`

Download the pinned packages into the cache

A library's dependencies are not in a node_modules: `sofi gen` reads their types from this cache, at the versions [pins] holds, for registry and path dependencies alike, and never uses the network. `sofi fetch` fills the cache from the registry the Sofi config routes each package to, checks each tarball against the pin's integrity hash, and skips packages that are already there. `sofi add`, `update` and `init` fetch the same way. A path library's dependency that is not pinned or not cached is a problem naming it: run `sofi add` or `sofi fetch`.

With --manifest (no config file) the packages are the `dependencies` and `peerDependencies` of the nearest package.json above the manifest, resolved through the registry like a registry library's; no lockfile of the library is read, so the versions can differ from the ones its author locked.

A package is at \<cache>/npm/\<algorithm>/\<hex>/, named by the integrity of its tarball (sha512 and the digest in lowercase hex). `sofi fetch` unpacks into a sibling directory and renames it into place only after the tarball matched the integrity, without storing a separate verification marker. A cache hit requires real algorithm and digest directories and a regular `package.json`. A symlink at any of those three levels counts as a miss, including for type resolution, import maps and Cargo builds. Keep the cache root trusted: these checks do not rehash extracted files or protect against concurrent changes. `sofi gen`, `sofi vendor` and a later `sofi fetch` look for the directory of the integrity of the pin; a package that is not there is fetched again or reported as not cached. Directories named \<name>@\<version> from an older sofi are ignored.

```text
Usage: sofi fetch [OPTIONS]
```

**Options**

- `--manifest <PATH>`: The library's custom-elements.json; the nearest package.json above it is resolved like a registry library's [default: the `[pins]` of the config file]
- `--config <PATH>`: The config file read when there is no `--manifest` Default: `sofi.toml`.

```text
Examples:
  $ sofi fetch
  $ sofi fetch --manifest ui/custom-elements.json

The cache is $XDG_CACHE_HOME/sofi, else ~/.cache/sofi.
Exit status: 0 done, 2 error.
```

## `sofi why`

Show which entries pull a package in

`sofi why <package>` resolves the tree of [dependencies] as `sofi update` does and prints, for each entry that reaches the package, the chain from the entry down to it: `@acme/ui-kit > lit`. A path library is an entry too, and the packages its package.json asks for start its chain. A package that no entry reaches is an error that lists the entries. With --format json it prints one `{"kind": "chain", "package": ..., "chain": [...]}` object per line.

```text
Usage: sofi why [OPTIONS] <PACKAGE>
```

**Arguments**

- `<PACKAGE>`: The package to explain, for example `lit`

**Options**

- `--config <PATH>`: The config file to read Default: `sofi.toml`.
- `--format <FORMAT>`: How the chains are printed on stdout: `text`, or `json` for one object per line Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line

```text
Examples:
  $ sofi why lit
  $ sofi why @acme/icons --format json

Exit status: 0 done, 2 error, also when no entry requests the package.
```

## `sofi pins`

List the pinned versions of the config

Lists the versions [pins] of the config holds, one `<name> <version>` line per pin in the order of the names. It reads the config alone: nothing is fetched and nothing is written. With --format json each line is `{"kind":"pin","name":"...","version":"..."}`. A config file that is not there is an error.

```text
Usage: sofi pins [OPTIONS]
```

**Options**

- `--config <PATH>`: The config file to read Default: `sofi.toml`.
- `--format <FORMAT>`: How the pins are printed: `text`, or `json` for one object per line Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line

```text
Examples:
  $ sofi pins
  $ sofi pins --format json

Exit status: 0 done, 2 error.
```

## `sofi prune`

Drop the pins no entry needs any more

Resolves the entries of [dependencies] with every pin held and drops from [pins] each package the search did not pick, printing `- <name> <version>` for each (`{"kind":"pruned","name","version"}` with --format json). A pin that stays is written as it was. When every pin is needed it prints `nothing to prune` (`{"kind":"nothing_to_prune"}` with --format json), writes nothing and succeeds. --dry-run says what would be written and writes nothing.

```text
Usage: sofi prune [OPTIONS]
```

**Options**

- `--config <PATH>`: The config file to write Default: `sofi.toml`.
- `--format <FORMAT>`: How the dropped pins are printed: `text`, or `json` for one object per line Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line
- `--dry-run`: Say what would be written and write nothing

```text
Examples:
  $ sofi prune
  $ sofi prune --dry-run

Exit status: 0 done, also when every pin is needed; 2 error.
```

## `sofi gen`

Write Rust code for each custom-elements.json

Pass --manifest with --output to generate from specific manifests. By default, sofi reads sofi.toml and generates Rust for [dependencies] entries that specify an output. Files that are already up to date are left alone.

A tag glob of --only and --except takes `*` for any run of characters and `?` for one character. A --rename pattern takes `*` only: `?` is an error there. Every key of a [dependencies] entry is listed at https://github.com/easymikey/sofi/blob/main/docs/reference/sofi-toml.md.

```text
Usage: sofi gen [OPTIONS]
```

**Options**

- `--manifest <PATH>`: One or more custom-elements.json paths. Requires `--output`

**Output**

- `-o, --output <OUTPUT>`: Output directory, or a `.rs` file when there is one manifest
- `--backend <BACKEND>`: What the generated code plugs into: `html` (plain markup strings), `maud` (`maud::Render`), `dioxus` (a component per element) or `leptos` (a module of leptos components) [default: html]
  - `html`: Plain markup strings
  - `maud`: `maud::Render` impls
  - `dioxus`: A component per element
  - `leptos`: A module of leptos components
- `--layout <LAYOUT>`: How the code is split: `file` (a file per manifest), `modules` (`-o` is a directory with `mod.rs` and a file per element) or `features` (as `modules`, each element behind the cargo feature named after its tag) [default: file]
  - `file`: A file per manifest
  - `modules`: A directory with `mod.rs` and a file per element
  - `features`: As `modules`, each module behind a cargo feature named after its tag
- `--loader <LOADER>`: How the page loads the library: `import-map` generates import map and module script helpers, `bundle` leaves loading to the library's bundle [default: import-map]
  - `import-map`: Generate import map and module script helpers
  - `bundle`: The page loads the library's bundle itself
- `--print-features`: With the features layout, print the `[features]` table for Cargo.toml in text mode or a `features` record with `--format json`
- `--types <TYPES>`: Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
- `--meta`: Emit reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`, `STATES`, `CSS_PROPERTIES`)
- `--serde`: Emit manual `serde::Serialize` and `serde::Deserialize` impls on literal-union attribute enums
- `--tokens <PATH>`: CSS files whose `--*` custom properties become `pub mod tokens` constants

**Select elements**

- `--only <GLOBS>`: Only elements whose tag matches one of these globs (separated by spaces or commas) (`*` any text, `?` one character)
- `--except <GLOBS>`: Skip elements whose tag matches one of these globs (separated by spaces or commas) (`*` any text, `?` one character)
- `--rename <FROM=TO>`: Rename tags, for example `sl-*=acme-*`; patterns have the same number of `*`, none (one exact tag) or one (the rest of the tag). The first rule that matches renames the tag; Rust names keep the original tag
- `--strip-prefix <PREFIX>`: Omit a literal tag prefix from generated Rust names, for example `sl-` for `sl-button`
- `--used`: Tree-shake generated bindings to components used in project sources

**Config**

- `--config <PATH>`: Read manifests from `[dependencies]` entries with an `output`. Use `version` for a registry package or `path` for a local directory. A package used only for vendoring can omit both the manifest and `output` Default: `sofi.toml`.

**Report**

- `--check`: Write nothing; exit 1 with a diff for each output that differs from the generated code
- `--format <FORMAT>`: How diagnostics and drift are printed: `text` on stderr, or `json` for one object per line on stdout Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line

**Custom data**

- `--vscode-data <PATH>`: Also write VS Code `html.customData` JSON for the elements to this file
- `--css-data <PATH>`: Also write VS Code `css.customData` JSON (custom properties, parts as pseudo-elements) to this file

```text
Examples:
  $ sofi gen
  $ sofi gen --manifest custom-elements.json -o src/elements.rs
  $ sofi gen --manifest a.json b.json -o src/generated/ --only 'sl-*' --rename 'sl-*=acme-*' --check

Exit status: 0 clean, 1 drift under --check, 2 error.
Output formats: https://github.com/easymikey/sofi/blob/main/docs/reference/errors.md#json-output
```

## `sofi diff`

Compare the elements of two manifests

Elements are compared as the generated Rust sees them. Exits 1 when a change is major.

```text
Usage: sofi diff [OPTIONS] <OLD> <NEW>
```

**Arguments**

- `<OLD>`: The custom-elements.json before the change
- `<NEW>`: The custom-elements.json after the change

**Options**

- `--types <TYPES>`: Directory both manifests' module paths are relative to, searched for `.d.ts` files [default: none]
- `--only <GLOBS>`: Only elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
- `--except <GLOBS>`: Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
- `--format <FORMAT>`: How changes are printed on stdout: `text`, or `json` for one object per line Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line

```text
Examples:
  $ sofi diff old/custom-elements.json new/custom-elements.json
  $ sofi diff old.json new.json --only 'sl-*' --format json

Exit status: 0 no major change, 1 major change, 2 error.
Output formats: https://github.com/easymikey/sofi/blob/main/docs/reference/errors.md#json-output
```

## `sofi build`

Build bindings and bundled assets into Cargo's OUT_DIR

Synchronizes the project's used custom-element bindings and bundled browser assets into the output directory using the local Sofi cache.

```text
Usage: sofi build [OPTIONS]
```

**Options**

- `--workspace <DIR>`: Project directory containing `Cargo.toml` or `sofi.toml` Default: `.`.
- `--out-dir <DIR>`: Output directory for generated bindings and bundled assets (defaults to `OUT_DIR`)
- `--axum`: Generate an Axum 0.8 asset router with debug-only live reload
- `--emit-cargo-rerun`: Print Cargo rebuild directives and warnings to stdout

```text
Examples:
  $ sofi build --out-dir target/sofi-out
  $ sofi build --workspace . --out-dir "$OUT_DIR" --emit-cargo-rerun

Exit status: 0 done, 2 error.
```

## `sofi css`

Write a content-hashed stylesheet from one local CSS file

No project configuration, Node, or JS build is needed. Use relative paths without `..` or symbolic links. The filename uses the first 12 hex digits of the final SHA-256 digest. Older hashes are not removed.

Sofi does not fetch, bundle or rebase `@import` or `url()` references. Serve the result at the original URL directory or mirror the referenced files relative to the new stylesheet URL.

```text
Usage: sofi css [OPTIONS] --out-dir <DIR> <INPUT>
```

**Arguments**

- `<INPUT>`: Local `.css` file

**Options**

- `--out-dir <DIR>`: Directory for `<stem>.<hash>.css`
- `--minify`: Run the native `lightningcss` CLI from PATH (never downloaded by Sofi)
- `--max-bytes <N>`: Reject output larger than this many bytes before writing
- `--check`: Report missing or changed output without writing

```text
Examples:
  $ sofi css styles/app.css --out-dir dist
  $ sofi css styles/app.css --out-dir dist --minify --max-bytes 20000 --check

Exit status: 0 clean, 1 drift under --check, 2 error (including budget exceeded).
```

## `sofi sync`

Fetch packages, scan used components, vendor or bundle JS, and generate Rust bindings

Runs the full project workflow configured in sofi.toml: fetches pinned packages into the cache (unless --offline is set), scans project sources when --used or [vendor] used = true is set, copies or bundles reachable ESM files into [vendor].dir when [vendor] is configured, and generates Rust bindings (rewriting IMPORT_MAP to the bundle URL when bundled). With --check, writes nothing and exits 1 if any vendored output or generated Rust file differs.

```text
Usage: sofi sync [OPTIONS]
```

**Options**

- `--config <PATH>`: Path to `sofi.toml` Default: `sofi.toml`.
- `--check`: Write nothing; exit 1 with drift if vendored outputs or generated Rust files differ
- `--used`: Tree-shake generated Rust bindings and vendored JS to components used in project sources
- `--bundle`: Bundle and minify reachable ESM modules into `<vendor.dir>/bundle.<hash>.js`
- `--offline`: Skip fetching packages from the network and use only the local cache

```text
Examples:
  $ sofi sync
  $ sofi sync --used --bundle
  $ sofi sync --offline
  $ sofi sync --check

Exit status: 0 clean, 1 drift under --check, 2 error.
```

## `sofi vendor`

Copy the JavaScript of the libraries into a directory a server serves

Copies what the generated import map points at: the built files of the libraries and their dependencies, from the cache into \<dir>/\<name>@\<version>/, so the web server can serve it under the import base (/vendor by default). Run `sofi fetch` first: a package the cache lacks, or holds with another integrity, is an error (`<name> <version> is not in the cache`, then `help: run sofi fetch`). Files that are already up to date are left alone. The paths an entry lists under `assets` in the config file (`"@acme/ui" = { version = "^2", assets = ["dist/assets"] }`) are copied too, whatever their files are, to the same place under the package; a path the package lacks is an error.

```text
Usage: sofi vendor [OPTIONS] [DIR]
```

**Arguments**

- `[DIR]`: The directory to write `<name>@<version>/...` into, for example `static/vendor` [default: `[vendor].dir` in `sofi.toml`]

**Options**

- `--manifest <PATH>`: The library's custom-elements.json; the nearest package.json above it is resolved like a registry library's [default: the path libraries and the `[pins]` of the config file]
- `--config <PATH>`: The config file read when there is no `--manifest` Default: `sofi.toml`.
- `--used`: Tree-shake vendored JS files to the ESM import graph of components used in project sources
- `--bundle`: Bundle and minify reachable ESM modules into a single content-hashed file

```text
Examples:
  $ sofi vendor static/vendor
  $ sofi vendor static/vendor --manifest ui/custom-elements.json

Exit status: 0 done, 2 error.
```

## `sofi lint`

Find unknown custom elements in HTML and maud files

Checks HTML files and the maud `html!` blocks of `.rs` files against custom-elements.json manifests. By default, loads the libraries configured in sofi.toml (or --config); pass --manifest to check against a single explicit manifest. Exits 1 when anything is found.

```text
Usage: sofi lint [OPTIONS] <FILES>...
```

**Arguments**

- `<FILES>...`: HTML files, and `.rs` files whose maud `html! { … }` blocks are checked

**Options**

- `--manifest <PATH>`: The custom-elements.json the markup uses [default: libraries configured in `sofi.toml`]
- `--config <PATH>`: Read libraries from this config file when `--manifest` is omitted Default: `sofi.toml`.
- `--types <TYPES>`: Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
- `--rename <FROM=TO>`: Rename tags as `sofi gen --rename` does, for example `sl-*=acme-*`; repeatable, the first rule that matches renames the tag
- `--format <FORMAT>`: How markup findings are printed on stdout: `text`, or `json` for one object per line Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line

```text
Examples:
  $ sofi lint templates/*.html
  $ sofi lint --manifest custom-elements.json templates/*.html
  $ sofi lint --manifest custom-elements.json src/pages.rs --format json

Exit status: 0 no findings, 1 markup findings, 2 command error.
Output formats: https://github.com/easymikey/sofi/blob/main/docs/reference/errors.md#json-output
```

## `sofi outdated`

Show where each pin stands against the newest version

Resolves every registry entry of [dependencies] for any version and tells it with its pin: `<name> <pin> -> <newest>` when the pin is behind, `<name> <pin> up to date`, or `<name> not pinned, newest <newest>`. The newest version is the `latest` tag of the registry, else the highest version; the range of sofi.toml does not limit it. With --format json each entry is `{"kind":"outdated"|"current"|"unpinned","name","pinned","newest"}`, `pinned` being null without a pin. Nothing is written. A config file with no registry entry is an error.

```text
Usage: sofi outdated [OPTIONS]
```

**Options**

- `--config <PATH>`: The config file to read Default: `sofi.toml`.
- `--format <FORMAT>`: How the entries are printed Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line

```text
Examples:
  $ sofi outdated
  $ sofi outdated --format json

Exit status: 0 done, 2 error.
```

## `sofi audit`

Show the advisories of the pinned packages

Resolves the pinned tree of sofi.toml and asks the registry of each package, through npm's bulk advisory endpoint, what it warns of the pinned version. Each advisory is a line `<name> <version>: <id> <title>`; with --format json it is `{"kind":"advisory","name","version","id","title"}`. Nothing is written. A registry that has no such endpoint is an error.

```text
Usage: sofi audit [OPTIONS]
```

**Options**

- `--config <PATH>`: The config file to read Default: `sofi.toml`.
- `--format <FORMAT>`: How the advisories are printed Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line

```text
Examples:
  $ sofi audit
  $ sofi audit --format json

Exit status: 0 no advisory, 1 advisory, 2 error.
```

## `sofi completions`

Print the completion script of a shell

The script is built from the flags of the command line, so it always matches the binary. Write it where the shell looks for completions.

```text
Usage: sofi completions [OPTIONS] <SHELL>
```

**Arguments**

- `<SHELL>`: The shell to write the script for
  - `bash`:
  - `elvish`:
  - `fish`:
  - `powershell`:
  - `zsh`:

```text
Examples:
  $ sofi completions bash > ~/.local/share/bash-completion/completions/sofi
  $ sofi completions zsh > ~/.zfunc/_sofi
  $ sofi completions fish > ~/.config/fish/completions/sofi.fish

Exit status: 0 done.
```

## `sofi man`

Print the man page of sofi or of one command

The page is roff, built from the flags of the command line, so it always matches the binary. With no argument it is the page of `sofi`; a command name prints the page of that command.

```text
Usage: sofi man [OPTIONS] [COMMAND]
```

**Arguments**

- `[COMMAND]`: The command to print the page of, for example `gen`; none prints the page of `sofi`

**Options**

- `--dir <DIR>`: Write the page of `sofi` and of every command into this directory, as `sofi.1` and `sofi-<command>.1`

```text
Examples:
  $ sofi man > sofi.1
  $ sofi man gen > sofi-gen.1

Exit status: 0 done, 2 no such command.
```

## `sofi explain`

Explain a diagnostic code or list all codes

Read the built-in catalog without loading project files or using the network. A code is case sensitive. Each explanation includes a fix, incorrect and corrected examples, and related codes. With --format json, print one object per line.

```text
Usage: sofi explain [OPTIONS] <CODE|--list>
```

**Arguments**

- `[CODE]`: Diagnostic code, for example SOFI0001

**Options**

- `--list`: List codes and titles
- `--format <FORMAT>`: Output format Default: `text`.
  - `text`: Human-readable lines
  - `json`: One JSON object per line

```text
Examples:
  $ sofi explain SOFI0001
  $ sofi explain --list
  $ sofi explain SOFI0002 --format json

Exit status: 0 done, 2 unknown code or invalid arguments.
```

## `sofi registry`

Manage npm registry routes in the Sofi config

```text
Usage: sofi registry [OPTIONS] <COMMAND>
```

**Commands**

- [`sofi registry set`](#sofi-registry-set): Set the npm registry for one scope
- [`sofi registry add`](#sofi-registry-add): Write a named npm registry and its scope routes
- [`sofi registry default`](#sofi-registry-default): Set the npm registry for packages without a scope route

**Options**

- `--color <WHEN>`: Control color in human-readable output on stderr. In `auto` mode, use color only on a terminal when `CI` and `NO_COLOR` are unset and `TERM` is not `dumb`. Use `always` to override these checks. JSON output never uses color. Default: `auto`.
  - `auto`:
  - `always`:
  - `never`:
- `-q, --quiet`: Print warnings and results only
- `-v, --verbose`: Print every file read and every request made

## `sofi registry set`

Set the npm registry for one scope

Routes direct and transitive packages in this scope to the URL. Writes the active Sofi config, preserving other scope routes, the default registry URL and pins. The destination keeps its existing TLS policy unless --no-strict-ssl is supplied.

```text
Usage: sofi registry set [OPTIONS] <SCOPE> <URL>
```

**Arguments**

- `<SCOPE>`: The npm scope to route, such as @acme
- `<URL>`: The URL of the npm registry

**Options**

- `--no-strict-ssl`: Skip TLS certificate verification for all requests to this registry URL
- `--config <PATH>`: The config file to write Default: `sofi.toml`.

```text
Examples:
  $ sofi registry set @acme https://npm.acme.dev/
  $ sofi registry set @acme-icons https://npm.acme.dev/ --config Cargo.toml

Exit status: 0 done, 2 error.
```

## `sofi registry add`

Write a named npm registry and its scope routes

Writes [registries.\<name>] in sofi.toml or Cargo metadata. Run it again with the same name to replace its URL and scopes. The registry applies to every package in the listed scopes, including transitive dependencies. Certificate verification is enabled unless --no-strict-ssl is set.

```text
Usage: sofi registry add [OPTIONS] --url <URL> --scope <SCOPE> <NAME>
```

**Arguments**

- `<NAME>`: The name of this registry in the Sofi config

**Options**

- `--url <URL>`: The URL of the npm registry
- `--scope <SCOPE>`: An npm scope this registry serves. Repeat for further scopes
- `--no-strict-ssl`: Skip TLS certificate verification for this registry
- `--config <PATH>`: The config file to write Default: `sofi.toml`.

```text
Examples:
  $ sofi registry add acme --url https://npm.acme.dev/ --scope @acme
  $ sofi registry add acme --url https://npm.acme.dev/ --scope @acme --scope @acme-icons --config Cargo.toml

Exit status: 0 done, 2 error.
```

## `sofi registry default`

Set the npm registry for packages without a scope route

Writes registry in sofi.toml or Cargo metadata. Named registries and their scope routes remain in the config.

```text
Usage: sofi registry default [OPTIONS] <URL>
```

**Arguments**

- `<URL>`: The URL of the npm registry

**Options**

- `--config <PATH>`: The config file to write Default: `sofi.toml`.

```text
Examples:
  $ sofi registry default https://npm.acme.dev/repository/npm-group/
  $ sofi registry default https://npm.acme.dev/ --config Cargo.toml

Exit status: 0 done, 2 error.
```
