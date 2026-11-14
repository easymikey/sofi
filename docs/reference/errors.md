# Errors

An error ends the command with exit status 2. It prints `error: <message>` on stderr, and `help: <line>` when a line of `.npmrc` would fix it. A message that has a next step ends with it, as in `run `sofi fetch``. With `--format json`, `gen`, `diff` and `lint` print `{"kind":"error","message"}` instead.

## Registry and `.npmrc`

`sofi add`, `update`, `init`, `remove` and `fetch` read registries and tokens from `.npmrc`, the one beside the config file, then `~/.npmrc`.

- Refused request (401 or 403): `npm.acme.dev needs a token for @acme/ui-kit`, then `help: add this line to .npmrc: //npm.acme.dev/:_authToken=${NPM_TOKEN}`. Add the line and set `NPM_TOKEN`; sofi never writes a token.
- Unset variable: `the environment variable NPM_TOKEN, used by an .npmrc line, is not set`. Export the variable the token line names.
- Unknown package of an unrouted scope: `package @acme/ui-kit was not found on registry.npmjs.org`, then `help: if @acme is a private scope, add this line to .npmrc: @acme:registry=https://…`. Add the line, or run `sofi add` with `--registry URL`.
- Changed tarball: `registry changed the tarball of lit@3.3.1; check it, then rerun with --accept-tarball-change`. The registry served another integrity for a pinned version, and nothing is written. Check the package, then rerun with the flag to pin the new integrity.

## Resolution

- Conflict: `no version of lit satisfies ^2.0.0 (asked by @acme/legacy@1.0.0) and ^3.1.0 (asked by @acme/ui-kit@1.1.0)`. Two roots ask ranges no version meets. Change the range of one entry in `[dependencies]`, or update the package that asks the older range.
- Range: `<name>: cannot read the range <range> (asked by <who>): <reason>`. Fix the range in `sofi.toml` or tell the library's author about the range in its package.json.

## `[pins]` and the cache

These come from `sofi gen` and `build.rs`, which read the cache offline, and from `sofi vendor`. A `sofi.toml` problem is prefixed with the file and the entry: `sofi.toml [dependencies] "@acme/ui": `.

- Missing pin: `` @acme/ui has no pin in [pins]; run `sofi add` or `sofi update` to write it ``. A registry dependency, or a dependency of a path library, has no pin.
- Pin outside the range: `` the pin 1.2.3 does not satisfy ^2; run `sofi update` ``. The range in `[dependencies]` was edited by hand.
- Not cached: `` @acme/ui@1.2.3 is not in the cache; run `sofi fetch` ``, and from `sofi vendor` `` @acme/ui@1.2.3: not in the cache; run `sofi fetch` ``. The cache lacks the package, or holds it with another integrity than the pin.
- No cache directory: `no cache directory: set XDG_CACHE_HOME or HOME`.
- Tarball mismatch, from `sofi fetch`: `@acme/ui@1.0.0: the tarball does not match its integrity hash`. The downloaded file differs from the pin or lock entry; nothing is installed. A lock entry with only a `sha1-` integrity says `only sha512 integrity is supported`.

## `sofi.toml`

- No `[dependencies]`: `sofi.toml has no [dependencies]: run `sofi add <package>` to add a library`.
- Invalid TOML or an unknown key: `sofi.toml: line 2: missing field `output``, with the line of the entry.
- No source: `[dependencies] "@acme/ui": has neither path nor version: set `path` to a library folder or `version` to an npm range`. Both set: `has both path and version`.
- Registry URL (`--registry`, or `registry=` in `.npmrc`): `` `npm.acme.dev` is not a registry URL: start it with https://, for example https://npm.acme.dev/ ``. A URL with a user name or password is refused: put a token in `.npmrc`.

## Generation

Each `sofi_core::Error` variant, its text and how to fix it. Only the variants listed here are documented so far.

- `Glob`: `tag glob "SL-BUTTON" has 'S', which a custom element name cannot have; did you mean "sl-button"?`. Write the glob in lower case; the suggestion appears when the lower-case glob matches a tag.
- `RenamedTag`: `renaming <sl-button> with "sl-*" = "Acme-*" gives "Acme-button", which is not a custom element name`. Fix the `to` pattern of the named rule so the result is lower case, starts with a letter and has a `-`.
- `Placement`: `cannot place "": is empty`. Give a non-empty path relative to the output root, without `..`, that overlaps no other placement.
- `NoElements`: `nothing to generate: "custom-elements.json" declares no custom element`. Check the manifest path and that the manifest lists custom elements.
- `NothingSelected`: `nothing to generate: no element of "custom-elements.json" is left after only and except`. Loosen `only` or `except`, or check the manifest has the elements.
