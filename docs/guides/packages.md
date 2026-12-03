# Packages and vendoring

## Registry packages and offline cache

`sofi add` resolves the dependency tree, fetches tarballs, and writes exact versions and `sha512` hashes to `[pins]` in `sofi.toml`:

```sh
sofi add '@shoelace-style/shoelace@^2' --backend maud --output src/shoelace.rs
```

In CI or a fresh checkout, populate `$XDG_CACHE_HOME/sofi` (`~/.cache/sofi`) before generating or vendoring; `sofi gen` and `build.rs` never hit the network:

```sh
sofi fetch
sofi gen
sofi vendor static/vendor
```

## Local library folders

Pass a path starting with `.`, `/`, or `~` (or an existing directory beside `sofi.toml`) to add a local package with a `package.json` `customElements` field:

```sh
sofi add ../ui-kit --backend maud --output src/ui.rs
```

sofi reads `package.json` (`dependencies` and `peerDependencies`, ignoring `package-lock.json`) and pins transitive packages in `[pins]`. Re-run `sofi gen` and `sofi vendor static/vendor` after rebuilding the library.

## Private registries and `.npmrc`

Route a scope with `--registry`, then add an env-expanded auth token line to `.npmrc` beside `sofi.toml` (sofi never writes tokens):

```sh
sofi add @acme/ui-kit --registry https://npm.acme.dev/
echo '//npm.acme.dev/:_authToken=${NPM_TOKEN}' >> .npmrc
export NPM_TOKEN=...
```

## Bundles, autoloaders, and plain scripts

| Setup | `sofi.toml` entry | Behaviour |
| --- | --- | --- |
| Standalone bundle | `loader = "bundle", bundle = "dist/ui.min.js", assets = ["dist/ui.min.js.map"]` | Omits import map; `sofi vendor` copies only the bundle (and optional `.map`) |
| Autoloader | `loader = "bundle"` | Omits import map; `sofi vendor` copies package files for the autoloader script |
| Plain JS script | `"htmx.org" = "^2.0.0"` | No `customElements` manifest; `sofi gen` skips it, `sofi vendor` copies it |

Load bundles, autoloaders, and plain scripts with a normal `<script>` tag pointing into `/vendor/<name>@<version>/...`.

## Updating and diffing

```sh
sofi update                        # move pins within [dependencies] ranges and print element diffs
sofi diff old.json new.json        # compare two manifests (exits 1 on major changes)
sofi gen --check                   # verify generated Rust matches sofi.toml in CI
```
