# Errors

An error ends the command with exit status 2. It prints as a [miette](https://docs.rs/miette) report on stderr: `× <message>`, one `╰─▶ <cause>` per cause, and `help: <line>` when a next step fixes it; a warning prints with `⚠` instead of `×`. A cause that has its own help prints it as a nested block under `╰─▶`, with its own `×` and `help:`. Colour and the drawing characters follow the terminal: colour only when stderr is a terminal and `NO_COLOR` is unset. Long lines are never wrapped.

## JSON output

With `--format json`, each result on stdout and each diagnostic on stderr is one compact JSON object with a `kind`.

| Command | Line |
| --- | --- |
| `gen` | `{"kind":"write","path","diff"}`, `{"kind":"remove","path"}`, `{"kind":"keep","path"}`: one per file written, removed and kept, or with `--check` due to be written or removed |
| `gen --print-features` | `{"kind":"features","features":{"sl-button":[]}}` when the features layout produces Cargo features. Each key names a feature and its array lists its dependencies. |
| `gen` | `{"kind":"warn","manifest","diagnostic":{..}}` |
| any | Diagnostic fields include `kind`, `message`, `severity`, `causes`, `labels`, and `related`. The `kind` matches `severity` and is `error`, `warning`, or `advice`. The optional `help` comes from the diagnostic or its nearest cause with help. |
| `diff` | `{"kind":"change","magnitude":"major"\|"minor","tag","change"}` |
| `lint` | `{"kind":"finding","file","line","tag","message"}` |

`sofi add --format json` prints one record per changed pin on stdout. The kinds `added`, `repacked`, and `pruned` have `name` and `version` fields. The kind `updated` has `name`, `from`, and `to` fields, with the old and new versions. When no pins change, stdout is empty. Progress messages and diagnostics go to stderr.

`sofi update --format json` prints the same pin records as `add`, then one `change` record per element change. Each element record has `package`, `magnitude` (`major` or `minor`), `tag`, and `change` fields. When no pins change, stdout is empty. Progress messages and diagnostics, including warnings when a package's elements cannot be compared, go to stderr.

`remove` and `prune` print `{"kind":"pruned","name","version"}` per dropped pin. `remove` also prints `{"kind":"unused_output","path"}` when its former generated file remains. `prune` prints `{"kind":"nothing_to_prune"}` when it drops no pins. `outdated`, `audit`, `pins` and `why` print the objects named in `sofi <command> --help`.

## Registry and `.npmrc`

`sofi add`, `update`, `init`, `remove` and `fetch` read registries and tokens from `.npmrc`, the one beside the config file, then `~/.npmrc`.

- Refused request (401 or 403): `cannot ask the registry`, the cause `the registry npm.acme.dev refused to send @acme/ui-kit without a token`, then `help: add the line //npm.acme.dev/:_authToken=${NPM_TOKEN} to .npmrc`. Add the line and set `NPM_TOKEN`; sofi never writes a token.
- Unset variable: `the variable NPM_TOKEN that .npmrc uses is not set`, then `help: set NPM_TOKEN, or remove the .npmrc line that uses it`. Export the variable the token line names.
- Unknown package of an unrouted scope: `cannot ask the registry`, the cause `package @acme/ui-kit was not found on registry.npmjs.org`, then `help: if @acme is private, add the line @acme:registry=<URL> to .npmrc`. Any registry failure of a package comes under `cannot ask the registry`, with the failure as the cause. Add the line, or run `sofi add` with `--registry URL`.
- Changed tarball: `the registry changed the tarball of lit@3.3.1`, then `help: check it, then run again with --accept-tarball-change`. The registry served another integrity for a pinned version, and nothing is written. Check the package, then rerun with the flag to pin the new integrity.

## Resolution

- Conflict: `no version of lit satisfies ^2.0.0 asked by @acme/legacy@1.0.0 and ^3.1.0 asked by @acme/ui-kit@1.1.0`. Two roots ask ranges no version meets. Change the range of one entry in `[dependencies]`, or update the package that asks the older range.
- Unreadable dependency: `@acme/ui-kit@1.1.0 has a dependency lit that cannot be read`, with the cause `<range> is not an npm range` (or `<name> is not a package name`). Tell the library's author about the range in its package.json.

## `[pins]` and the cache

These come from `sofi gen` and `build.rs`, which read the cache offline, and from `sofi vendor`. A problem of an entry of `sofi.toml` is its own block: the head names the entry and the file (`cannot use the entry @acme/ui of sofi.toml`, or `sofi.toml: the entry @acme/ui cannot be used` for an entry with no source), the cause says what is wrong with it, and every broken entry gets a block:

```text
  × cannot use the entry @sofi-fixtures/ui-kit of sofi.toml
  ╰─▶   × lit@3.3.1 is not in the cache
        help: run sofi fetch
```

- Missing pin: `@acme/ui has no pin in [pins]` as the cause, then `help: run sofi update`. A registry dependency, or a dependency of a path library, has no pin.
- Pin outside the range: `the pin 1.2.3 does not satisfy ^2`, then `help: run sofi update`. The range in `[dependencies]` was edited by hand.
- Not cached: `@acme/ui@1.2.3 is not in the cache`, then `help: run sofi fetch`, from `sofi gen` and `sofi vendor` alike. The cache lacks the package, or holds it with another integrity than the pin.
- No cache directory: from `sofi gen` `there is no cache directory`, then `help: set XDG_CACHE_HOME or HOME`; from the commands that fetch `no cache directory: set XDG_CACHE_HOME or HOME`.
- Tarball mismatch, from `sofi fetch`: `cannot download @acme/ui@1.0.0`, the cause `the tarball does not match its pinned integrity`. The downloaded file hashes to none of the pin's digests, with the pin's algorithm (sha256, sha384 or sha512); nothing is installed.
- Local and registry failures of a download are told apart: `cannot write <cache path>` with `help: check that the cache directory is writable and the disk has room`; `cannot download @acme/ui@1.0.0`, the cause `the tarball of @acme/ui is not a readable archive` (not gzip, cut short or past the size limit); the cause `the packument of @acme/ui from npm.acme.dev is not valid` or `npm.acme.dev lists no version 1.0.0 of @acme/ui`. Only a failed connection says `did not answer`, with `help: check the network and run again`.
- Bad integrity, when `sofi.toml` or the registry's answer is read: `sha1-AQID has no sha256, sha384 or sha512 digest` for a hash of a weaker algorithm only, `sha512-AQID has a sha512 digest of 3 bytes, not 64` for a digest of the wrong length. Of several hashes, only those of the strongest algorithm count, and a tarball that matches any of them passes.

## `sofi.toml`

- No `[dependencies]`: `sofi.toml has no [dependencies] table`, then `help: run sofi add <package> to add a library`.
- Invalid TOML or an unknown key: `cannot read sofi.toml`, with the TOML reader's message as the cause, its line and a marker under the column.
- No source: `sofi.toml: the entry @acme/ui cannot be used`, the cause `it has neither path nor version` and `help: set path to a library folder or version to an npm range`. Both set: the cause `it has both path and version` and `help: keep path for a library folder or version for an npm package`.
- Registry URL in `.npmrc`: `the value of registry in .npmrc is not a registry URL`, the cause `npm.acme.dev is not an https URL` and `help: start the URL with https, as in https://npm.acme.dev`. Plain `http://` to another machine says `would send the token unencrypted`, with `help: use https, or http only for localhost, 127.0.0.1 or [::1]`. A URL with a user name or password says `the URL https://npm.acme.dev carries a user name or password` (the name and password are not printed), with `help: remove the user name and password, and put a token in .npmrc`. For `--registry`, the CLI prints `invalid value for '--registry <URL>'` followed by a correction. It omits the rejected argument.

## Warnings

A step that fails after the work is done, and leaves it as it was, prints a block like an error with `⚠` in place of `×`, and the command ends with status 0.

- `sofi remove` cannot resolve what remains, so it keeps every pin: `⚠ cannot prune the pins`, a `╰─▶` line for the failure and `help: run sofi update`. When the cause is a broken entry of `sofi.toml` there is one block per entry, with `help: fix the entry, then run sofi update`.
- `sofi update` cannot compare the elements of a dependency whose pin moved: `⚠ cannot compare the elements of @acme/ui-kit`, with the reason as the cause: `@acme/ui-kit@1.1.0 is not in the cache` (then `help: run sofi fetch`), `@acme/ui-kit 1.1.0 has no customElements`, `cannot read the package.json of @acme/ui-kit 1.1.0` with the system's reason, or an error of the manifest. Each error of a manifest is its own block.
- `sofi gen` warns of what a manifest skips, as `⚠ in custom-elements.json, duplicate tag <x-a> in "a.js", keeping the first`, and of a file in the output it did not write, as `⚠ src/ui.rs is not generated by sofi so it is kept`; `--quiet` hides both.

## Generation

Each `sofi::Error` variant, its text and how to fix it. Only the variants listed here are documented so far. In `sofi gen` an error about one manifest comes under the manifest, with the variant's text as the first cause and its reason as the next:

```text
  × cannot generate from ../ui-kit/dist/custom-elements.json
  ╰─▶ renaming <ui-button> with "ui-*" = "*" gives "button", which is not a custom element name
```

- `RenamedTag`: `renaming <sl-button> with "sl-*" = "*" gives "button", which is not a custom element name`. Fix the `to` pattern of the named rule so the result starts with a letter and has a `-`.
- `RenameCollision`: `<sl-button> and <x-button> both become <x-button> by the rename "sl-*" = "x-*"`. Two kept elements get one tag, so one struct would render the other element. Narrow `only`, or change the rule so the tags stay apart.
- The `--only`, `--except` and `--rename` flags and the `only`, `except` and `rename` keys of `sofi.toml` are checked when they are read: a bad glob or rule stops the command before any manifest is opened, and `--rename` takes lower-case globs on both sides. Only the first bad flag is reported. `Elements::only`, `except` and `rename` take `TagGlob` and `RenameRule` values, so a bad one fails where the build script parses it, for example `"X Y".parse::<TagGlob>()?`.
- `Placement`: `cannot place ""`, with the cause `the path is empty`. Give a non-empty path relative to the output root, without `..`, that overlaps no other placement.
- `NoElements`: `nothing to generate, "custom-elements.json" declares no custom element`. Check the manifest path and that the manifest lists custom elements.
- `NothingSelected`: `nothing to generate, no element of "custom-elements.json" is left after only and except`. Loosen `only` or `except`, or check the manifest has the elements.
