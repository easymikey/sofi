# CLI

The `sofi` binary has nine subcommands. The `[dependencies]` keys of `sofi.toml` are in [sofi-toml.md](sofi-toml.md).

An error prints `sofi: <message>` on stderr, and `sofi: help: <line>` when a line of `.npmrc` would fix it; [errors.md](errors.md) lists them.

```text
Rust types from a Custom Elements Manifest: the sofi command and its library

Usage: sofi <COMMAND>

Commands:
  gen     Write a Rust module for each custom-elements.json
  init    Ask what to add and how the project uses it, then run `sofi add`; flags answer the questions, and without a terminal the rest takes defaults
  diff    Compare the elements of two custom-elements.json files as the generated Rust sees them; exit 1 when a change is breaking
  lint    Check custom elements in HTML files and maud `html!` blocks of `.rs` files against a manifest; exit 1 when anything is found
  fetch   Download the packages of `[pins]` into the cache `sofi gen` reads dependency types from (with `--manifest`, those the library's package-lock.json names); `sofi gen` itself never uses the network
  vendor  Copy the JavaScript the generated import map points at, the library's built files and its dependencies from the cache, into a directory the web server serves (`sofi fetch` first)
  add     Add a library from an npm registry to `sofi.toml`: resolve its tree, write the entry and the `[pins]`, and fetch the packages; a library directory is added as a path dependency
  remove  Remove a library from `sofi.toml` and the `[pins]` nothing needs any more; the generated file is left alone
  update  Move the `[pins]` to the newest versions the ranges of `[dependencies]` allow, for the named packages (all without a name), and fetch them; a range is never rewritten
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help     Print help
  -V, --version  Print version
```

## sofi gen

```text
Write a Rust module for each custom-elements.json

Usage: sofi gen [OPTIONS] [MANIFESTS]...

Arguments:
  [MANIFESTS]...
          Paths to custom-elements.json files; none runs every `[dependencies]` entry of the config file instead

Options:
  -o, --output <OUTPUT>
          Output directory, or a `.rs` file when there is one manifest

      --config <PATH>
          The config file read when no manifests are given: one `[dependencies]` entry per run, keyed by the npm package name, with the keys `path` (the library directory), `output` (required path), `types` (path), `backend` (`html`, `maud`, `dioxus`, `leptos`), `layout` (`file`, `modules`, `features`), `only` and `except` (lists of tag globs) and `rename` (list of `FROM=TO`)

          [default: sofi.toml]

      --types <TYPES>
          Directory of the `.d.ts` files the manifest's module paths map onto; default: `types` in package.json next to the manifest, else the manifest's directory

      --only <ONLY>
          Only elements whose tag matches one of these `*` globs

      --except <EXCEPT>
          Skip elements whose tag matches one of these `*` globs

      --rename <FROM=TO>
          Rename tags: `FROM=TO`, patterns with the same count of `*`, none (one exact tag) or one (the rest of the tag); repeatable, the first rule that matches a tag renames it. Rust names keep the original tag

      --check
          Write nothing; exit 1 with a diff for outputs that differ from the generated code

      --layout <LAYOUT>
          `file`: a file per manifest; `modules`: `-o` is a directory with `mod.rs` and a file per element; `features`: as `modules`, each element module behind the cargo feature named after its tag; default: `file`

          Possible values:
          - file:     A file per manifest
          - modules:  A directory with `mod.rs` and a file per element
          - features: As `modules`, each element module behind the cargo feature named after its tag

      --print-features
          With `--layout features`, print the `[features]` table for Cargo.toml

      --backend <BACKEND>
          What the generated code plugs into: `maud` adds `maud::Render`, `dioxus` a component per element, `leptos` a module of leptos components; default: `html`

          Possible values:
          - html:   Plain markup strings
          - maud:   `maud::Render` impls
          - dioxus: A component per element
          - leptos: A module of leptos components

      --format <FORMAT>
          How diagnostics and drift are printed on stderr: `json` is one object per line

          Possible values:
          - text: Human-readable lines
          - json: One JSON object per line

          [default: text]

  -q, --quiet
          Print no diagnostics

      --vscode-data <PATH>
          Also write VS Code `html.customData` JSON for the elements here

      --css-data <PATH>
          Also write VS Code `css.customData` JSON (custom properties, parts as pseudo-elements) here

  -h, --help
          Print help (see a summary with '-h')

Examples:
  sofi gen custom-elements.json -o src/elements.rs
  sofi gen a.json b.json -o src/generated/ --only 'sl-*' --rename 'sl-*=acme-*' --check
  sofi gen          # every [dependencies] entry of sofi.toml

Exit status: 0 clean, 1 drift under --check, 2 error.
```

The `--config` text above omits the key `version` of a registry dependency; [sofi-toml.md](sofi-toml.md) lists every key. A tag glob of `--only` and `--except` takes `*` for any run of characters and `?` for one character. A `--rename` pattern takes `*` only: `?` in it is an error.

## sofi init

Asks what to add and how the project uses it, then runs the same code as `sofi add`. The questions, each skipped when a flag or the argument answers it: what to add (a package from a registry, or a library in a folder), the package name or the folder (a folder is checked like `sofi add` checks it, and asked again when it is no library), the backend, whether `build.rs` regenerates the code (only for a library folder: a registry package with `--build-rs` is an error that says to run `sofi init <name> --commit`) or the generated file is committed, and for a committed file the output path (default as in `sofi add`). `--output` and `--build-rs` exclude each other, as do `--build-rs` and `--commit`. When the registry does not know a package of a scope no `.npmrc` line routes, init asks for the registry URL of the scope and `sofi add` appends the line to `.npmrc`; when a token is missing it prints the `.npmrc` line with `${NPM_TOKEN}` and stops, and it never asks for a token. With `--build-rs` it writes `build.rs` when the project has none, else it prints the lines to add; both print the `[build-dependencies]` line for Cargo.toml and the `include!(concat!(env!("OUT_DIR"), "/elements.rs"))` line. Last it prints what `sofi add` printed, then the next steps: `sofi gen` to run for a committed file, a hint to put `importmap()` (maud: `importmap_markup()`) in the page head, and `sofi vendor <dir>` to run. init does not run `sofi gen` itself, so gen keeps its own flags and errors. An existing `sofi.toml` is added to. Esc or Ctrl-C ends init before anything is written. Without a terminal on stdin no question is asked: every answer that no flag gives takes its default (backend `html`, committed file), and a missing package or folder is an error.

```text
Ask what to add and how the project uses it, then run `sofi add`; flags answer the questions, and without a terminal the rest takes defaults

Usage: sofi init [OPTIONS] [SPEC]

Arguments:
  [SPEC]
          `name`, `name@range` or a library directory; asked when missing

Options:
      --backend <BACKEND>
          What the generated code plugs into; default: `html`

          Possible values:
          - html:   Plain markup strings
          - maud:   `maud::Render` impls
          - dioxus: A component per element
          - leptos: A module of leptos components

      --output <PATH>
          A `.rs` file, or a directory; default: `src/<package name>.rs`

      --registry <URL>
          Appends `@scope:registry=URL` to the `.npmrc` next to the config file

      --build-rs
          `build.rs` regenerates the code

      --commit
          The generated file is committed; the default

      --config <PATH>
          The config file to write; created when missing

          [default: sofi.toml]

  -h, --help
          Print help (see a summary with '-h')

Examples:
  sofi init
  sofi init @acme/ui-kit --backend maud --output src/ui.rs
  sofi init ../ui-kit --build-rs

Exit status: 0 done, 2 error or cancelled.
```

## sofi diff

```text
Compare the elements of two custom-elements.json files as the generated Rust sees them; exit 1 when a change is breaking

Usage: sofi diff [OPTIONS] <OLD> <NEW>

Arguments:
  <OLD>
          The manifest before

  <NEW>
          The manifest after

Options:
      --types <TYPES>
          Directory both manifests' module paths are relative to, searched for `.d.ts` files; default: none

      --only <ONLY>
          Only elements whose tag matches one of these `*` globs

      --except <EXCEPT>
          Skip elements whose tag matches one of these `*` globs

      --format <FORMAT>
          How changes are printed on stdout: `json` is one object per line

          Possible values:
          - text: Human-readable lines
          - json: One JSON object per line

          [default: text]

  -h, --help
          Print help (see a summary with '-h')

Example:
  sofi diff old/custom-elements.json new/custom-elements.json --only 'sl-*'

Exit status: 0 no breaking change, 1 breaking change, 2 error.
```

## sofi lint

```text
Check custom elements in HTML files and maud `html!` blocks of `.rs` files against a manifest; exit 1 when anything is found

Usage: sofi lint [OPTIONS] --manifest <MANIFEST> <FILES>...

Arguments:
  <FILES>...
          HTML files, and `.rs` files whose maud `html! { … }` blocks are checked

Options:
      --manifest <MANIFEST>
          The custom-elements.json the markup uses

      --types <TYPES>
          Directory of the `.d.ts` files the manifest's module paths map onto; default: `types` in package.json next to the manifest, else the manifest's directory

      --rename <FROM=TO>
          Rename tags: `FROM=TO`, as in `sofi gen`; repeatable, the first rule that matches a tag renames it

      --format <FORMAT>
          How findings are printed on stdout: `json` is one object per line

          Possible values:
          - text: Human-readable lines
          - json: One JSON object per line

          [default: text]

  -h, --help
          Print help (see a summary with '-h')

Example:
  sofi lint --manifest custom-elements.json templates/*.html src/pages.rs

Exit status: 0 no finding, 1 finding, 2 error.
```

## sofi add

`sofi add <name>[@range]` resolves the library and everything it needs from the registries `.npmrc` routes each package to, with the ranges of the other registry dependencies of `sofi.toml` and what its path libraries depend on kept satisfied, then fetches the packages into the cache. It writes the entry `"<name>" = { version, backend, output }` and replaces `[pins]` with the exact version and integrity of every package of the tree. A name with no range gets `^<version picked>`; a given range is written as given. The rest of the file, comments and formatting included, is kept, and a missing `sofi.toml` is created. The default `output` is `src/<package name without its scope>.rs`.

Adding a name that is already in `[dependencies]` changes only the keys given as flags (and the range, when one is given) and resolves again. `--registry URL` appends `@scope:registry=URL` to the `.npmrc` next to the config file, creating it, unless the line is there; it needs a scoped name, and it never writes a token. For each package whose pin is new or changed it prints `+ lit 3.2.1` or `~ lit 3.1.0 -> 3.2.1`. A missing `.npmrc` scope or token is an error that prints the line to add. When the registry serves a pinned version with another integrity than its pin, `sofi add` stops with `registry changed the tarball of <name>@<version>` and writes nothing; `--accept-tarball-change` pins the new integrity.

`sofi add <dir>`, where the argument starts with `.`, `/` or `~` or names an existing directory beside the config file, adds a path dependency: the key is the `name` of the directory's package.json, which must have a `customElements` field (an error naming the file otherwise, and nothing is written), and the entry is `"<name>" = { path = "<dir as given, relative to the config file>", backend, output }` with the same defaults and flags. Every root is resolved again so `[pins]` stays right: the ranges of the registry entries, and the `dependencies` and `peerDependencies` of the package.json of every path library, the new one included (`optionalDependencies` and `devDependencies` are skipped), as Deno resolves a path dependency through the project's pins. The pins of the whole tree are fetched into the cache. The library needs no `package-lock.json`, and none is read. Two roots that ask incompatible ranges of one package are an error naming both askers, such as `@acme/legacy@1.0.0` and `@sofi-fixtures/ui-kit@1.0.0 (path ../ui-kit)`. It prints `+ <name> (path <dir>)`. `--registry` with a directory is an error.

```text
Add a library from an npm registry to `sofi.toml`: resolve its tree, write the entry and the `[pins]`, and fetch the packages

Usage: sofi add [OPTIONS] <SPEC>

Arguments:
  <SPEC>
          `name` or `name@range` (`@scope/name@range` for a scoped package); no range keeps the entry's range, else writes `^` and the version picked. A library directory (starting with `.`, `/` or `~`, or an existing one beside the config file), adds a path dependency

Options:
      --backend <BACKEND>
          What the generated code plugs into; default: the entry's, else `html`

          Possible values:
          - html:   Plain markup strings
          - maud:   `maud::Render` impls
          - dioxus: A component per element
          - leptos: A module of leptos components

      --output <PATH>
          A `.rs` file, or a directory; default: the entry's, else `src/<package name>.rs`

      --registry <URL>
          Appends `@scope:registry=URL` to the `.npmrc` next to the config file, for a scoped package; a token is never written

      --config <PATH>
          The config file to write; created when missing

          [default: sofi.toml]

      --accept-tarball-change
          Pins the new integrity of a pinned version whose tarball the registry changed, instead of stopping

  -h, --help
          Print help (see a summary with '-h')

Examples:
  sofi add @acme/ui-kit
  sofi add @acme/ui-kit@^1 --backend maud --output src/ui.rs
  sofi add @acme/ui-kit --registry https://npm.acme.dev/
  sofi add ../ui-kit

A pin line is printed for each package that is new (+) or changed (~).
Registries and tokens come from .npmrc.
Exit status: 0 done, 2 error.
```

## sofi remove

`sofi remove <name>` deletes the `[dependencies]` entry `<name>`, resolves the roots that remain with every current pin held at its version, and replaces `[pins]`: packages nothing needs any more are dropped, and `- <name> <version>` is printed for each. The rest of the file, comments included, is kept. The generated output file is not deleted: it is named (`src/ui.rs is no longer generated; delete it if unused`). Files vendored by `sofi vendor` are not touched either, because sofi does not record the directory. A name that is not in `[dependencies]` is an error listing the names the file has, and nothing is written. When the registry cannot be reached, `sofi remove` still deletes the entry, keeps every pin with its stored integrity and prints `pins not pruned: <error>; run sofi update`.

```text
Remove a library from `sofi.toml` and the `[pins]` nothing needs any more; the generated file is left alone

Usage: sofi remove [OPTIONS] <NAME>

Arguments:
  <NAME>  The dependency, as `[dependencies]` names it

Options:
      --config <PATH>  The config file to write [default: sofi.toml]
  -h, --help           Print help

Examples:
  sofi remove @acme/ui-kit

A line `- name version` is printed for each pin dropped.
Exit status: 0 done, 2 error.
```

## sofi update

`sofi update [<name>...]` resolves again within the ranges of `[dependencies]` and never rewrites a range, as `cargo update` does. The pins of the named packages and of everything their trees need are ignored, so those move to the newest versions the ranges allow; every other pin is held. With no name every pin is free. The packages that are new are fetched into the cache and `[pins]` is replaced. It prints `~ <name> <old> -> <new>` for each pin that moved (`+` for a new pin, `-` for a dropped one), then, for each dependency whose own version moved, the element changes between its old and new manifest in the cache, as `sofi diff` prints them (`breaking <ui-button> attribute ...`, `additive <ui-card> element added`). When no pin moves it prints `everything is current` and writes nothing. A name that is in neither `[dependencies]` nor `[pins]` is an error. Resolution errors keep their `.npmrc` help line. A pinned version whose tarball the registry changed stops the update, as in `sofi add`, unless `--accept-tarball-change` is given.

```text
Move the `[pins]` to the newest versions the ranges of `[dependencies]` allow, for the named packages (all without a name), and fetch them; a range is never rewritten

Usage: sofi update [OPTIONS] [NAMES]...

Arguments:
  [NAMES]...  The packages to update; none updates every pin

Options:
      --config <PATH>          The config file to write [default: sofi.toml]
      --accept-tarball-change  Pins the new integrity of a pinned version whose tarball the registry changed, instead of stopping
  -h, --help                   Print help

Examples:
  sofi update
  sofi update @acme/ui-kit

A line `~ name old -> new` is printed for each pin moved, then the element
changes of the dependencies that moved, as `sofi diff` prints them.
Exit status: 0 done, 2 error.
```

## sofi fetch

A library's dependencies are not in a `node_modules`: `sofi gen` reads their types from a cache, at the versions `[pins]` holds, for registry and path dependencies alike. `sofi fetch` fills that cache from the registry `.npmrc` routes each package to, checks each tarball against the pin's `integrity` hash, and skips packages that are already there. `sofi add`, `update` and `init` fetch the same way; `sofi gen` and `build.rs` read the cache offline. A path library's dependency that is not pinned or not cached is a problem naming it: run `sofi add` or `sofi fetch`. With `--manifest` (no config file) the packages come from the library's `package-lock.json`, the nearest one above the manifest; without a lock that is an error: run `npm install` in it once.

```text
Download the packages of `[pins]` into the cache `sofi gen` reads dependency types from (with `--manifest`, those the library's package-lock.json names); `sofi gen` itself never uses the network

Usage: sofi fetch [OPTIONS]

Options:
      --manifest <MANIFEST>  The library's custom-elements.json; its package-lock.json is the nearest one above it. Default: the `[pins]` of the config file
      --config <PATH>        The config file read when there is no `--manifest` [default: sofi.toml]
  -h, --help                 Print help

Examples:
  sofi fetch --manifest ui/custom-elements.json
  sofi fetch        # every pin of sofi.toml

The cache is $XDG_CACHE_HOME/sofi, else ~/.cache/sofi.
Exit status: 0 done, 2 error.
```

A package is at `<cache>/npm/<name>@<version>/`. `sofi fetch` writes the verified integrity into the file `.sofi-integrity` of that directory. `sofi gen`, `sofi vendor` and a later `sofi fetch` count a cached package only when that file holds the integrity of the pin or lock entry; any other package is fetched again or reported as not cached.

## sofi vendor

`sofi vendor <dir>` copies the JavaScript the generated import map points at, the library's built files and its dependencies from the cache, into `<dir>/<name>@<version>/`, so the web server can serve it under the import base (`/vendor` by default). Run `sofi fetch` first: a package the cache lacks, or holds with another integrity, is an error: `` <name>@<version>: not in the cache; run `sofi fetch` ``. Files that are already up to date are left alone.

```text
Copy the JavaScript the generated import map points at, the library's built files and its dependencies from the cache, into a directory the web server serves (`sofi fetch` first)

Usage: sofi vendor [OPTIONS] <DIR>

Arguments:
  <DIR>  The directory to write `<name>@<version>/...` into

Options:
      --manifest <MANIFEST>  The library's custom-elements.json; its package-lock.json is the nearest one above it. Default: the path libraries and the `[pins]` of the config file
      --config <PATH>        The config file read when there is no `--manifest` [default: sofi.toml]
  -h, --help                 Print help

Examples:
  sofi vendor static/vendor --manifest ui/custom-elements.json
  sofi vendor static/vendor        # the path libraries and pins of sofi.toml

Files that are already up to date are left alone.
Exit status: 0 done, 2 error.
```

## JSON lines

With `--format json` every line on the output is one JSON object with a `kind`.

| Command | Line |
| --- | --- |
| `gen` | `{"kind":"write","path","diff"}`, `{"kind":"remove","path"}`, `{"kind":"keep","path"}` |
| `gen` | `{"kind":"warn","manifest","diagnostic":{..}}`, `{"kind":"error","message"}` |
| `diff` | `{"kind":"change","impact":"breaking"\|"additive","tag","change"}` |
| `lint` | `{"kind":"finding","file","line","tag","message"}` |

With `gen --check --format json`, each effect is one line.
