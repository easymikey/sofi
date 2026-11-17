# sofi.toml
`sofi gen` with no manifests runs every entry of the `[dependencies]` table of `sofi.toml` (path set by `--config`). The table is required; `[pins]` is optional. Unknown keys are an error, in the file, in an entry and in a pin. A problem of an entry names it: `sofi.toml [dependencies] "@acme/ui": <problem>`.

An entry is keyed by the npm package name and generates the library's `customElements` manifest. Paths are relative to the directory of `sofi.toml`.

An entry needs exactly one of `path` and `version`: neither is the error `has neither path nor version`, both is `has both path and version`. A file without a `[dependencies]` table is an error that says to run `sofi add`.

- `path`: path, exclusive with `version`. The library directory. Its `package.json` must have a `name` equal to the key and a `customElements` field; the manifest is that file. The library's `dependencies` and `peerDependencies` come from `[pins]` and the cache, as for a registry dependency; its `package-lock.json`, if any, is not read.
- `version`: npm range, exclusive with `path`. A registry dependency: the library is the package `[pins]` holds for the key, in the cache `sofi fetch` fills (`<cache>/npm/<algorithm>/<hex>`, named by the pin's integrity); its `package.json` is read as for a path. The pin must satisfy the range. `sofi gen` never uses the network.
- `output`: path, required for a library. A `.rs` file, or a directory. An entry without it is a script dependency.
- `types`: path, default: `types` in the package.json next to the manifest, else the manifest's directory. Directory of the `.d.ts` files the module paths map onto.
- `backend`: `"html"`, `"maud"`, `"dioxus"` or `"leptos"`, default `"html"`. What the generated code plugs into.
- `layout`: `"file"`, `"modules"` or `"features"`, default `"file"`. A file; a directory with `mod.rs` and a file per element; as `modules` with each element module behind the cargo feature named after its tag.
- `only`: list of tag globs (`*` any run of characters, `?` one character), default empty (all tags). Tags to keep.
- `except`: list of tag globs, default empty. Tags to drop.
- `rename`: list of `"FROM=TO"` strings, default empty. Rename tags; the first rule that matches a tag wins.

## Script dependencies
A package without a `customElements` field (htmx, Alpine) has no manifest and no Rust to generate. `sofi add htmx.org` writes it as a bare range, or as a table with only `version`; the entry has no `output`, `backend`, `layout`, `types`, `only`, `except` or `rename`, and any of them without an `output` is an error. `sofi add` says `htmx.org has no customElements: pinned for vendoring, no Rust generated`, and `--backend` or `--output` on such a package is an error. `sofi gen` and `sofi gen --check` skip the entry; the package is pinned in `[pins]`, fetched by `sofi fetch` and copied by `sofi vendor` like any pin. An entry that has an `output` but whose package has no `customElements` is still the error `has no customElements field inside the package`. The import map does not list script dependencies; a page loads one by its vendored path, for example `<script src="/vendor/htmx.org@2.0.4/dist/htmx.min.js"></script>`.

## `[pins]`
Written by `sofi add`, `sofi update` and `sofi remove`, not by hand: the exact `version` of every package of the resolved tree (the registry dependencies, the `dependencies` and `peerDependencies` of the path libraries, and everything they need), and the `integrity` (`sha512-...`) its tarball must have. Each pin has these two keys and no other. `sofi add` and `sofi update` replace the whole table. A pin keeps its stored integrity: when the registry serves another tarball for a pinned version, they stop unless `--accept-tarball-change` is given. `sofi fetch` downloads each pin missing from the cache from the registry `.npmrc` routes its name to, and refuses a tarball that does not match the pin. `sofi gen` reads the pinned versions to find the `.d.ts` files of the library's dependencies in the cache. `sofi vendor` copies them too.

```toml
[dependencies]
"@shoelace-style/shoelace" = { path = "../shoelace", backend = "maud", output = "src/shoelace.rs", only = ["sl-*"], rename = ["sl-*=acme-*"] }
```

```toml
[dependencies]
"@acme/ui" = { version = "^1.2.0", backend = "maud", output = "src/ui.rs" }

[pins]
"@acme/ui" = { version = "1.2.3", integrity = "sha512-..." }
"lit" = { version = "3.2.1", integrity = "sha512-..." }
```

```toml
[dependencies]
"htmx.org" = "^2.0.0"
alpinejs = { version = "^3.14.0" }
```
