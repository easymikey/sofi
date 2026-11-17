# CLI

The `sofi` binary has ten subcommands. The `[dependencies]` keys of `sofi.toml` are in [sofi-toml.md](sofi-toml.md).

An error prints as a [miette](https://docs.rs/miette) report on stderr: `× <message>`, one `╰─▶ <cause>` per cause, and `help: <line>` when a next step fixes it; a warning prints with `⚠` instead of `×`. Colour and the drawing characters follow the terminal: colour only when stderr is a terminal and `NO_COLOR` is unset. Long lines are never wrapped. [errors.md](errors.md) lists the errors.

```text
Typed Rust from the Custom Elements Manifest of a web component library.

USAGE
  sofi <command> [flags]

GET A LIBRARY
  init      Ask what to add and how to use it, then add it
  add       Add a library from an npm registry or a folder
  remove    Remove a library and the pins nothing needs any more
  update    Move the pinned versions to the newest the ranges allow
  fetch     Download the pinned packages into the cache
  why       Show which entries pull a package in
  pins      List the pinned versions of the config
  prune     Drop the pins no entry needs any more

GENERATE
  gen       Write Rust code for each custom-elements.json
  diff      Compare the elements of two manifests

SHIP
  vendor    Copy the JavaScript of the libraries into a directory a server serves

CHECK
  lint      Find unknown custom elements in HTML and maud files
  outdated  Show where each pin stands against the newest version
  audit     Show the advisories of the pinned packages

FLAGS
  -h, --help     Show help for a command
  -V, --version  Show the version of sofi

EXAMPLES
  $ sofi add @acme/ui-kit --registry https://npm.acme.dev/
  $ sofi gen
  $ sofi vendor static/vendor

LEARN MORE
  Run `sofi <command> --help` for the flags and examples of a command.
  Documentation: https://github.com/easymikey/sofi/tree/main/docs
```

## sofi gen

```text
Write Rust code for each custom-elements.json

Name the manifests and an output, or name none and generate every entry of [dependencies] in sofi.toml. Files that are already up to date are left alone.

Usage: sofi gen [OPTIONS] [MANIFESTS]...

Arguments:
  [MANIFESTS]...
          Paths to custom-elements.json files; none generates every `[dependencies]` entry of the config file

Options:
  -h, --help
          Print help (see a summary with '-h')

Output:
  -o, --output <OUTPUT>
          Output directory, or a `.rs` file when there is one manifest

      --backend <BACKEND>
          What the generated code plugs into: `html` (plain markup strings), `maud` (`maud::Render`), `dioxus` (a component per element) or `leptos` (a module of leptos components) [default: html]

          Possible values:
          - html:   Plain markup strings
          - maud:   `maud::Render` impls
          - dioxus: A component per element
          - leptos: A module of leptos components

      --layout <LAYOUT>
          How the code is split: `file` (a file per manifest), `modules` (`-o` is a directory with `mod.rs` and a file per element) or `features` (as `modules`, each element behind the cargo feature named after its tag) [default: file]

          Possible values:
          - file:     A file per manifest
          - modules:  A directory with `mod.rs` and a file per element
          - features: As `modules`, each element module behind the cargo feature named after its tag

      --print-features
          With `--layout features`, print the `[features]` table for Cargo.toml

      --types <TYPES>
          Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]

Select elements:
      --only <GLOBS>
          Only elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)

      --except <GLOBS>
          Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)

      --rename <FROM=TO>
          Rename tags, for example `sl-*=acme-*`; patterns have the same number of `*`, none (one exact tag) or one (the rest of the tag). Repeatable, the first rule that matches renames the tag; Rust names keep the original tag

Config:
      --config <PATH>
          The config file read when no manifests are given. Each `[dependencies]` entry is keyed by its npm package name and takes the keys `path` (the library folder) or `version` (an npm range, for a registry package), `output` (required), `types`, `backend`, `layout` (as the flags), `only` and `except` (lists of globs) and `rename` (a list of `FROM=TO`)

          [default: sofi.toml]

Report:
      --check
          Write nothing; exit 1 with a diff for each output that differs from the generated code

      --format <FORMAT>
          How diagnostics and drift are printed on stderr: `text`, or `json` for one object per line

          Possible values:
          - text: Human-readable lines
          - json: One JSON object per line

          [default: text]

  -q, --quiet
          Print no diagnostics

Editor data:
      --vscode-data <PATH>
          Also write VS Code `html.customData` JSON for the elements to this file

      --css-data <PATH>
          Also write VS Code `css.customData` JSON (custom properties, parts as pseudo-elements) to this file

EXAMPLES
  $ sofi gen
  $ sofi gen custom-elements.json -o src/elements.rs
  $ sofi gen a.json b.json -o src/generated/ --only 'sl-*' --rename 'sl-*=acme-*' --check

Exit status: 0 clean, 1 drift under --check, 2 error.
```

The `--config` text above omits the key `version` of a registry dependency; [sofi-toml.md](sofi-toml.md) lists every key. A tag glob of `--only` and `--except` takes `*` for any run of characters and `?` for one character. A `--rename` pattern takes `*` only: `?` in it is an error.

## sofi init

Asks what to add and how the project uses it, then runs the same code as `sofi add`. The questions, each skipped when a flag or the argument answers it: what to add (a package from a registry, or a library in a folder), the package name or the folder (a folder is checked like `sofi add` checks it, and asked again when it is no library), the backend, whether `build.rs` regenerates the code (only for a library folder: a registry package with `--build-rs` is an error that says to run `sofi init <name> --commit`) or the generated file is committed, and for a committed file the output path (default as in `sofi add`). `--output` and `--build-rs` exclude each other, as do `--build-rs` and `--commit`. When the registry does not know a package of a scope no `.npmrc` line routes, init asks for the registry URL of the scope and `sofi add` appends the line to `.npmrc`; when a token is missing it prints the `.npmrc` line with `${NPM_TOKEN}` and stops, and it never asks for a token. With `--build-rs` it writes `build.rs` when the project has none, else it prints the lines to add; both print the `[build-dependencies]` line for Cargo.toml and the `include!(concat!(env!("OUT_DIR"), "/elements.rs"))` line. Last it prints what `sofi add` printed, then the next steps: `sofi gen` to run for a committed file, a hint to put `importmap()` (maud: `importmap_markup()`) in the page head, and `sofi vendor <dir>` to run. init does not run `sofi gen` itself, so gen keeps its own flags and errors. An existing `sofi.toml` is added to. Esc or Ctrl-C ends init before anything is written. Without a terminal on stdin no question is asked: every answer that no flag gives takes its default (backend `html`, committed file), and a missing package or folder is an error.

```text
Ask what to add and how to use it, then add it

Runs `sofi add` with your answers. Flags answer their questions; without a terminal every other question takes its default.

Usage: sofi init [OPTIONS] [SPEC]

Arguments:
  [SPEC]
          `name`, `name@range` or a library folder; asked when missing

Options:
      --backend <BACKEND>
          What the generated code plugs into [default: html]

          Possible values:
          - html:   Plain markup strings
          - maud:   `maud::Render` impls
          - dioxus: A component per element
          - leptos: A module of leptos components

      --output <PATH>
          A `.rs` file, or a directory [default: src/<package name>.rs]

      --registry <URL>
          Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file

      --build-rs
          Let build.rs regenerate the code

      --commit
          Commit the generated file [default]

      --config <PATH>
          The config file to write; created when missing

          [default: sofi.toml]

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi init
  $ sofi init @acme/ui-kit --backend maud --output src/ui.rs
  $ sofi init ../ui-kit --build-rs

Exit status: 0 done, 2 error or cancelled.
```

## sofi diff

```text
Compare the elements of two manifests

Elements are compared as the generated Rust sees them. Exits 1 when a change is major.

Usage: sofi diff [OPTIONS] <OLD> <NEW>

Arguments:
  <OLD>
          The custom-elements.json before the change

  <NEW>
          The custom-elements.json after the change

Options:
      --types <TYPES>
          Directory both manifests' module paths are relative to, searched for `.d.ts` files [default: none]

      --only <GLOBS>
          Only elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)

      --except <GLOBS>
          Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)

      --format <FORMAT>
          How changes are printed on stdout: `text`, or `json` for one object per line

          Possible values:
          - text: Human-readable lines
          - json: One JSON object per line

          [default: text]

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi diff old/custom-elements.json new/custom-elements.json
  $ sofi diff old.json new.json --only 'sl-*' --format json

Exit status: 0 no major change, 1 major change, 2 error.
```

## sofi lint

```text
Find unknown custom elements in HTML and maud files

Checks HTML files and the maud `html!` blocks of `.rs` files against a manifest. Exits 1 when anything is found.

Usage: sofi lint [OPTIONS] --manifest <MANIFEST> <FILES>...

Arguments:
  <FILES>...
          HTML files, and `.rs` files whose maud `html! { … }` blocks are checked

Options:
      --manifest <MANIFEST>
          The custom-elements.json the markup uses

      --types <TYPES>
          Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]

      --rename <FROM=TO>
          Rename tags as `sofi gen --rename` does, for example `sl-*=acme-*`; repeatable, the first rule that matches renames the tag

      --format <FORMAT>
          How errors are printed on stdout: `text`, or `json` for one object per line

          Possible values:
          - text: Human-readable lines
          - json: One JSON object per line

          [default: text]

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi lint --manifest custom-elements.json templates/*.html
  $ sofi lint --manifest custom-elements.json src/pages.rs --format json

Exit status: 0 no error, 1 error, 2 error.
```

## sofi add

`sofi add <name>[@range]` resolves the library and everything it needs from the registries `.npmrc` routes each package to, with the ranges of the other registry dependencies of `sofi.toml` and what its path libraries depend on kept satisfied, then fetches the packages into the cache. It writes the entry `"<name>" = { version, backend, output }` and replaces `[pins]` with the exact version and integrity of every package of the tree. A name with no range gets `^<version picked>`; a given range is written as given. The rest of the file, comments and formatting included, is kept, and a missing `sofi.toml` is created. The default `output` is `src/<package name without its scope>.rs`.

Adding a name that is already in `[dependencies]` changes only the keys given as flags (and the range, when one is given) and resolves again. `--registry URL` appends `@scope:registry=URL` to the `.npmrc` next to the config file, creating it, unless the line is there; it needs a scoped name, and it never writes a token. For each package whose pin is new or changed it prints `+ lit 3.2.1` or `~ lit 3.1.0 -> 3.2.1`. A missing `.npmrc` scope or token is an error that prints the line to add. When the registry serves a pinned version with another integrity than its pin, `sofi add` stops with `the registry changed the tarball of <name> <version>` and writes nothing; `--accept-tarball-change` pins the new integrity.

`sofi add <dir>`, where the argument starts with `.`, `/` or `~` or names an existing directory beside the config file, adds a path dependency: the key is the `name` of the directory's package.json, which must have a `customElements` field (an error naming the file otherwise, and nothing is written), and the entry is `"<name>" = { path = "<dir as given, relative to the config file>", backend, output }` with the same defaults and flags. Every root is resolved again so `[pins]` stays right: the ranges of the registry entries, and the `dependencies` and `peerDependencies` of the package.json of every path library, the new one included (`optionalDependencies` and `devDependencies` are skipped), as Deno resolves a path dependency through the project's pins. The pins of the whole tree are fetched into the cache. The library needs no `package-lock.json`, and none is read. Two roots that ask incompatible ranges of one package are an error naming both askers, such as `@acme/legacy@1.0.0` and `@sofi-fixtures/ui-kit@1.0.0 (path ../ui-kit)`. It prints `+ <name> (path <dir>)`. `--registry` with a directory is an error.

```text
Add a library from an npm registry or a folder

Resolves the package tree, writes the entry to [dependencies] and the [pins] of sofi.toml, and fetches the packages. A library folder is added as a path dependency. Registries and tokens come from .npmrc.

Usage: sofi add [OPTIONS] <SPEC>

Arguments:
  <SPEC>
          `name` or `name@range` (`@scope/name@range` for a scoped package), or a library folder (starting with `.`, `/` or `~`, or an existing one beside the config file). No range keeps the entry's range, else `^` and the version picked is written

Options:
      --backend <BACKEND>
          What the generated code plugs into [default: the entry's, else html]

          Possible values:
          - html:   Plain markup strings
          - maud:   `maud::Render` impls
          - dioxus: A component per element
          - leptos: A module of leptos components

      --output <PATH>
          A `.rs` file, or a directory [default: the entry's, else src/<package name>.rs]

      --registry <URL>
          Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file, never a token

      --config <PATH>
          The config file to write; created when missing

          [default: sofi.toml]

      --accept-tarball-change
          Pin the new integrity of a version whose tarball the registry changed, instead of stopping

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi add @acme/ui-kit
  $ sofi add @acme/ui-kit@^1 --backend maud --output src/ui.rs
  $ sofi add @acme/ui-kit --registry https://npm.acme.dev/
  $ sofi add ../ui-kit

A line is printed for each pin that is new (+) or changed (~).
Exit status: 0 done, 2 error.
```

## sofi remove

`sofi remove <name>` deletes the `[dependencies]` entry `<name>`, resolves the roots that remain with every current pin held at its version, and replaces `[pins]`: packages nothing needs any more are dropped, and `- <name> <version>` is printed for each. The rest of the file, comments included, is kept. The generated output file is not deleted: it is named (`src/ui.rs is no longer generated; delete it if unused`). Files vendored by `sofi vendor` are not touched either, because sofi does not record the directory. A name that is not in `[dependencies]` is an error listing the names the file has, and nothing is written. When the registry cannot be reached, `sofi remove` still deletes the entry, keeps every pin with its stored integrity and prints the warning `cannot prune the pins` with the error as its cause and the help `run sofi update`.

```text
Remove a library and the pins nothing needs any more

The generated Rust file is left alone.

Usage: sofi remove [OPTIONS] <NAME>

Arguments:
  <NAME>
          The dependency, as `[dependencies]` names it, for example `@acme/ui-kit`

Options:
      --config <PATH>
          The config file to write

          [default: sofi.toml]

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi remove @acme/ui-kit

A line `- name version` is printed for each pin dropped.
Exit status: 0 done, 2 error.
```

## sofi update

`sofi update [<name>...]` resolves again within the ranges of `[dependencies]` and never rewrites a range, as `cargo update` does. The pins of the named packages and of everything their trees need are ignored, so those move to the newest versions the ranges allow; every other pin is held. With no name every pin is free. The packages that are new are fetched into the cache and `[pins]` is replaced. It prints `~ <name> <old> -> <new>` for each pin that moved (`+` for a new pin, `-` for a dropped one), then, for each dependency whose own version moved, the element changes between its old and new manifest in the cache, as `sofi diff` prints them (`breaking <ui-button> attribute ...`, `additive <ui-card> element added`). When no pin moves it prints `everything is current` and writes nothing. A name that is in neither `[dependencies]` nor `[pins]` is an error. Resolution errors keep their `.npmrc` help line. A pinned version whose tarball the registry changed stops the update, as in `sofi add`, unless `--accept-tarball-change` is given.

```text
Move the pinned versions to the newest the ranges allow

Updates the named packages, or every pin when none is named, and fetches them. A range in [dependencies] is never rewritten.

Usage: sofi update [OPTIONS] [NAMES]...

Arguments:
  [NAMES]...
          The packages to update, for example `@acme/ui-kit`; none updates every pin

Options:
      --config <PATH>
          The config file to write

          [default: sofi.toml]

      --accept-tarball-change
          Pin the new integrity of a version whose tarball the registry changed, instead of stopping

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi update
  $ sofi update @acme/ui-kit

A line `~ name old -> new` is printed for each pin moved, then the element changes of the dependencies that moved, as `sofi diff` prints them.
Exit status: 0 done, 2 error.
```

## sofi why

`sofi why <package>` resolves the tree of `[dependencies]` as `sofi update` does and prints, for each entry that reaches the package, the chain from the entry down to it: `@acme/ui-kit > lit`. A path library is an entry too, and the packages its `package.json` asks for start its chain. A package that no entry reaches is an error that lists the entries. `--format json` prints one `{"package": ..., "chain": [...]}` object per line.

```text
Show which entries pull a package in

Usage: sofi why [OPTIONS] <PACKAGE>

Arguments:
  <PACKAGE>  The package to explain, for example `lit`

Options:
      --config <PATH>    The config file to read [default: sofi.toml]
      --format <FORMAT>  How the chains are printed on stdout: `text`, or `json` for one object per line [default: text]

EXAMPLES
  $ sofi why lit
  $ sofi why @acme/icons --format json

Exit status: 0 done, 2 error, also when no entry needs the package.
## sofi outdated

`sofi outdated` resolves every registry entry of `[dependencies]` for any version and tells it with its pin: `<name> <pin> -> <newest>` when the pin is behind, `<name> <pin> up to date`, or `<name> not pinned, newest <newest>`. The newest version is the `latest` tag of the registry, else the highest version; the range in `sofi.toml` does not limit it. With `--format json` each entry is `{"kind":"outdated"|"current"|"unpinned","name","pinned","newest"}`, `pinned` being `null` without a pin. Nothing is written. A config file with no registry entry is an error.

```text
Show where each pin stands against the newest version

Tells, for each registry entry of [dependencies], its pin and the newest version its registry offers: the `latest` tag, else the highest version. A range in sofi.toml does not limit it. Nothing is written.

Usage: sofi outdated [OPTIONS]

Options:
      --config <PATH>
          The config file to read

          [default: sofi.toml]

      --format <FORMAT>
          How the entries are printed

          Possible values:
          - text: Human-readable lines
          - json: One JSON object per line

          [default: text]

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi outdated
  $ sofi outdated --format json

A line `name pinned -> newest` is printed for each entry that is behind, `name pinned up to date` for the others.
Exit status: 0 done, 2 error.
```

## sofi audit

`sofi audit` resolves the pinned tree of `sofi.toml` and asks the registry of each package, through npm's bulk advisory endpoint, what it warns of the pinned version. Each advisory is a line `<name> <version>: <id> <title>`; with `--format json` it is `{"kind":"advisory","name","version","id","title"}`. Nothing is written. A registry that has no such endpoint is an error.

```text
Show the advisories of the pinned packages

Asks the registry of each package in the resolved tree what it warns of the pinned version. Nothing is written.

Usage: sofi audit [OPTIONS]

Options:
      --config <PATH>
          The config file to read

          [default: sofi.toml]

      --format <FORMAT>
          How the advisories are printed

          Possible values:
          - text: Human-readable lines
          - json: One JSON object per line

          [default: text]

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi audit
  $ sofi audit --format json

Each advisory prints one line `name version: id title`.
Exit status: 0 no advisory, 1 advisory, 2 error.
```

## sofi prune

`sofi prune` resolves the entries of `[dependencies]` with every pin held and drops from `[pins]` each package the search did not pick, printing `- <name> <version>` for each (`{"kind":"pruned","name","version"}` with `--format json`). A pin that stays is written as it was. When every pin is needed it is an error and nothing is written. `--dry-run` says what would be written and writes nothing.

```text
Drop the pins no entry needs any more

Resolves the entries of [dependencies] and removes from [pins] every package the search did not pick. A pin that stays is not changed.

Usage: sofi prune [OPTIONS]

EXAMPLES
  $ sofi prune
  $ sofi prune --dry-run

A line `- name version` is printed for each pin dropped.
Exit status: 0 done, 2 error, also when every pin is needed.
```

## sofi fetch

A library's dependencies are not in a `node_modules`: `sofi gen` reads their types from a cache, at the versions `[pins]` holds, for registry and path dependencies alike. `sofi fetch` fills that cache from the registry `.npmrc` routes each package to, checks each tarball against the pin's `integrity` hash, and skips packages that are already there. `sofi add`, `update` and `init` fetch the same way; `sofi gen` and `build.rs` read the cache offline. A path library's dependency that is not pinned or not cached is a problem naming it: run `sofi add` or `sofi fetch`. With `--manifest` (no config file) the packages are the `dependencies` and `peerDependencies` of the nearest `package.json` above the manifest, resolved through the registry like a registry library's; no lockfile of the library is read, so the versions can differ from the ones its author locked.

```text
Download the pinned packages into the cache

`sofi gen` reads dependency types from this cache and never uses the network. With --manifest, fetches the packages the library's package.json asks for, resolved like a registry library's, instead of the [pins] of sofi.toml.

Usage: sofi fetch [OPTIONS]

Options:
      --manifest <MANIFEST>
          The library's custom-elements.json; the nearest package.json above it is resolved like a registry library's [default: the `[pins]` of the config file]

      --config <PATH>
          The config file read when there is no `--manifest`

          [default: sofi.toml]

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi fetch
  $ sofi fetch --manifest ui/custom-elements.json

The cache is $XDG_CACHE_HOME/sofi, else ~/.cache/sofi.
Exit status: 0 done, 2 error.
```

A package is at `<cache>/npm/<algorithm>/<hex>/`, named by the integrity of its tarball (`sha512` and the digest in lowercase hex). `sofi fetch` unpacks into a sibling directory and renames it into place only after the tarball matched the integrity, so a directory that exists is verified and nothing is stored beside the files. `sofi gen`, `sofi vendor` and a later `sofi fetch` look for the directory of the integrity of the pin; a package that is not there is fetched again or reported as not cached. Directories named `<name>@<version>` from an older sofi are ignored.

## sofi pins

`sofi pins` lists the versions `[pins]` of the config holds, one `<name> <version>` line per pin in the order of the names. It reads the config alone: nothing is fetched and nothing is written. With `--format json` each line is `{"kind":"pin","name":"...","version":"..."}`. A config file that is not there is an error. Exit status: 0 done, 2 error.

## sofi vendor

`sofi vendor <dir>` copies the JavaScript the generated import map points at, the library's built files and its dependencies from the cache, into `<dir>/<name>@<version>/`, so the web server can serve it under the import base (`/vendor` by default). Run `sofi fetch` first: a package the cache lacks, or holds with another integrity, is an error: `<name> <version> is not in the cache`, then `help: run sofi fetch`. Files that are already up to date are left alone.

```text
Copy the JavaScript of the libraries into a directory a server serves

Copies what the generated import map points at: the built files of the libraries and their dependencies. Run `sofi fetch` first. Files that are already up to date are left alone.

Usage: sofi vendor [OPTIONS] <DIR>

Arguments:
  <DIR>
          The directory to write `<name>@<version>/...` into, for example `static/vendor`

Options:
      --manifest <MANIFEST>
          The library's custom-elements.json; the nearest package.json above it is resolved like a registry library's [default: the path libraries and the `[pins]` of the config file]

      --config <PATH>
          The config file read when there is no `--manifest`

          [default: sofi.toml]

  -h, --help
          Print help (see a summary with '-h')

EXAMPLES
  $ sofi vendor static/vendor
  $ sofi vendor static/vendor --manifest ui/custom-elements.json

Exit status: 0 done, 2 error.
```

## JSON lines

With `--format json` every line on the output is one JSON object with a `kind`; an error is miette's JSON object instead.

| Command | Line |
| --- | --- |
| `gen` | `{"kind":"write","path","diff"}`, `{"kind":"remove","path"}`, `{"kind":"keep","path"}` |
| `gen` | `{"kind":"warn","manifest","diagnostic":{..}}` |
| any | on an error, `{"message","severity","causes":[..],"labels":[],"related":[..]}` and `"help"` when there is one, as miette's JSON report prints it |
| `diff` | `{"kind":"change","magnitude":"major"\|"minor","tag","change"}` |
| `lint` | `{"kind":"finding","file","line","tag","message"}` |

With `gen --check --format json`, each effect is one line.
