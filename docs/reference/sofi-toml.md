# sofi.toml
`sofi gen` with no manifests runs every `[[gen]]` table of `sofi.toml` (path set by `--config`). Unknown keys are an error.

- `manifests`: list of paths, required. The custom-elements.json files of the entry.
- `output`: path, required. A `.rs` file, or a directory.
- `types`: path, default: `types` in the package.json next to the manifest, else the manifest's directory. Directory of the `.d.ts` files the module paths map onto.
- `backend`: `"html"`, `"maud"`, `"dioxus"` or `"leptos"`, default `"html"`. What the generated code plugs into.
- `layout`: `"file"`, `"modules"` or `"features"`, default `"file"`. A file per manifest; a directory with `mod.rs` and a file per element; as `modules` with each element module behind the cargo feature named after its tag.
- `only`: list of tag globs (`*` any run of characters, `?` one character), default empty (all tags). Tags to keep.
- `except`: list of tag globs, default empty. Tags to drop.
- `rename`: list of `"FROM=TO"` strings, default empty. Rename tags; the first rule that matches a tag wins.

```toml
[[gen]]
manifests = ["node_modules/@shoelace-style/shoelace/dist/custom-elements.json"]
output = "src/shoelace.rs"
backend = "maud"
only = ["sl-*"]
rename = ["sl-*=acme-*"]
```
