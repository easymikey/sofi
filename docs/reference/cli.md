# CLI

The `sofi` binary has six subcommands. The `[dependencies]` keys of `sofi.toml` are in [sofi-toml.md](sofi-toml.md).

```text
Command line for sofi: Rust types from a Custom Elements Manifest

Usage: sofi <COMMAND>

Commands:
  gen   Write a Rust module for each custom-elements.json
  init  Write a `sofi.toml` with an entry per package in `node_modules` that has a custom-elements.json
  diff  Compare the elements of two custom-elements.json files as the generated Rust sees them; exit 1 when a change is breaking
  lint  Check custom elements in HTML files and maud `html!` blocks of `.rs` files against a manifest; exit 1 when anything is found
  fetch  Download the packages of `[pins]` into the cache `sofi gen` reads dependency types from (with `--manifest`, those the library's package-lock.json names); the only command that uses the network
  add   Add a library from an npm registry to `sofi.toml`: resolve its tree, write the entry and the `[pins]`, and fetch the packages; a library directory is added as a path dependency
  help  Print this message or the help of the given subcommand(s)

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
          `file`: a file per manifest; `modules`: `-o` is a directory with `mod.rs` and a file per element; `features`: as `modules`, each element module behind the cargo feature named after its tag

          Possible values:
          - file:     A file per manifest
          - modules:  A directory with `mod.rs` and a file per element
          - features: As `modules`, each element module behind the cargo feature named after its tag
          
          [default: file]

      --print-features
          With `--layout features`, print the `[features]` table for Cargo.toml

      --backend <BACKEND>
          What the generated code plugs into: `maud` adds `maud::Render`, `dioxus` a component per element, `leptos` a module of leptos components

          Possible values:
          - html:   Plain markup strings
          - maud:   `maud::Render` impls
          - dioxus: A component per element
          - leptos: A module of leptos components
          
          [default: html]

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

## sofi init

```text
Write a `sofi.toml` with an entry per package in `node_modules` that has a custom-elements.json

Usage: sofi init [OPTIONS]

Options:
      --backend <BACKEND>
          The backend of every entry

          Possible values:
          - html:   Plain markup strings
          - maud:   `maud::Render` impls
          - dioxus: A component per element
          - leptos: A module of leptos components

  -h, --help
          Print help (see a summary with '-h')

Exit status: 0 written, 2 error.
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

Adding a name that is already in `[dependencies]` changes only the keys given as flags (and the range, when one is given) and resolves again. `--registry URL` appends `@scope:registry=URL` to the `.npmrc` next to the config file, creating it, unless the line is there; it needs a scoped name, and it never writes a token. For each package whose pin is new or changed it prints `+ lit 3.2.1` or `~ lit 3.1.0 -> 3.2.1`. A missing `.npmrc` scope or token is an error that prints the line to add.

`sofi add <dir>`, where the argument starts with `.`, `/` or `~` or names an existing directory beside the config file, adds a path dependency: the key is the `name` of the directory's package.json, which must have a `customElements` field (an error naming the file otherwise, and nothing is written), and the entry is `"<name>" = { path = "<dir as given, relative to the config file>", backend, output }` with the same defaults and flags. Every root is resolved again so `[pins]` stays right: the ranges of the registry entries, and the `dependencies` and `peerDependencies` of the package.json of every path library, the new one included (`optionalDependencies` and `devDependencies` are skipped), as Deno resolves a path dependency through the project's pins. The pins of the whole tree are fetched into the cache. The library needs no `package-lock.json`, and none is read. Two roots that ask incompatible ranges of one package are an error naming both askers, such as `@acme/legacy@1.0.0` and `@sofi-fixtures/ui-kit@1.0.0 (path ../ui-kit)`. It prints `+ <name> (path <dir>)`. `--registry` with a directory is an error.

```text
Add a library from an npm registry to `sofi.toml`: resolve its tree, write the entry and the `[pins]`, and fetch the packages

Usage: sofi add [OPTIONS] <SPEC>

Arguments:
  <SPEC>  `name` or `name@range` (`@scope/name@range` for a scoped package); no range keeps the entry's range, else writes `^` and the version picked. A library directory (starting with `.`, `/` or `~`, or an existing one beside the config file), adds a path dependency

Options:
      --backend <BACKEND>  What the generated code plugs into; default: the entry's, else `html` [possible values: html, maud, dioxus, leptos]
      --output <PATH>      A `.rs` file, or a directory; default: the entry's, else `src/<package name>.rs`
      --registry <URL>     Appends `@scope:registry=URL` to the `.npmrc` next to the config file, for a scoped package; a token is never written
      --config <PATH>      The config file to write; created when missing [default: sofi.toml]
  -h, --help               Print help

Examples:
  sofi add @acme/ui-kit
  sofi add @acme/ui-kit@^1 --backend maud --output src/ui.rs
  sofi add @acme/ui-kit --registry https://npm.acme.dev/
  sofi add ../ui-kit

A pin line is printed for each package that is new (+) or changed (~).
Registries and tokens come from .npmrc.
Exit status: 0 done, 2 error.
```

## sofi fetch

A library's dependencies are not in a `node_modules`: `sofi gen` reads their types from a cache, at the versions `[pins]` holds, for registry and path dependencies alike. `sofi fetch` fills that cache from the registry `.npmrc` routes each package to, checks each tarball against the pin's `integrity` hash, and skips packages that are already there. It is the only command that uses the network; `sofi gen` and `build.rs` read the cache offline. A path library's dependency that is not pinned or not cached is a problem naming it: run `sofi add` or `sofi fetch`. With `--manifest` (no config file) the packages come from the library's `package-lock.json`, the nearest one above the manifest; without a lock that is an error: run `npm install` in it once.

```text
Download the packages the library's package-lock.json names into the cache `sofi gen` reads dependency types from; the only command that uses the network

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

A package is at `<cache>/npm/<name>@<version>/`.

## JSON lines

With `--format json` every line on the output is one JSON object with a `kind`.

| Command | Line |
| --- | --- |
| `gen` | `{"kind":"write","path","diff"}`, `{"kind":"remove","path"}`, `{"kind":"keep","path"}` |
| `gen` | `{"kind":"warn","manifest","diagnostic":{..}}`, `{"kind":"error","message"}` |
| `diff` | `{"kind":"change","impact":"breaking"\|"additive","tag","change"}` |
| `lint` | `{"kind":"finding","file","line","tag","message"}` |

With `gen --check --format json`, each effect is one line.
