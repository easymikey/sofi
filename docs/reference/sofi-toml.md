# sofi.toml
`sofi gen` with no manifests runs every entry of the `[dependencies]` table of `sofi.toml` (path set by `--config`). The table is required; `[pins]` is optional. Unknown keys are an error, in the file, in an entry and in a pin. A problem of an entry names it: `sofi.toml [dependencies] "@acme/ui": <problem>`.

An entry is keyed by the npm package name and generates the library's `customElements` manifest. Paths are relative to the directory of `sofi.toml`.

An entry needs exactly one of `path` and `version`: neither is the error `needs a path`, both is `path and version are exclusive`.

- `path`: path, exclusive with `version`. The library directory. Its `package.json` must have a `name` equal to the key and a `customElements` field; the manifest is that file. The library's `dependencies` and `peerDependencies` come from `[pins]` and the cache, as for a registry dependency; its `package-lock.json`, if any, is not read.
- `version`: npm range, exclusive with `path`. A registry dependency: the library is the package `[pins]` holds for the key, in the cache `sofi fetch` fills (`<cache>/npm/<name>@<version>`); its `package.json` is read as for a path. The pin must satisfy the range. `sofi gen` never uses the network.
- `output`: path, required. A `.rs` file, or a directory.
- `types`: path, default: `types` in the package.json next to the manifest, else the manifest's directory. Directory of the `.d.ts` files the module paths map onto.
- `backend`: `"html"`, `"maud"`, `"dioxus"` or `"leptos"`, default `"html"`. What the generated code plugs into.
- `layout`: `"file"`, `"modules"` or `"features"`, default `"file"`. A file; a directory with `mod.rs` and a file per element; as `modules` with each element module behind the cargo feature named after its tag.
- `only`: list of tag globs (`*` any run of characters, `?` one character), default empty (all tags). Tags to keep.
- `except`: list of tag globs, default empty. Tags to drop.
- `rename`: list of `"FROM=TO"` strings, default empty. Rename tags; the first rule that matches a tag wins.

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
