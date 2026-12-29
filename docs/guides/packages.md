# Package workflow

In an existing Cargo project, initialize the configuration once. For example,
to see which dependency brings in `lit-html`:

```sh
sofi init
sofi add lit
sofi why lit-html
sofi update --dry-run
sofi update
sofi fetch
sofi build
```

`why` reads registry metadata only. Review the pin changes before running
`update`. Commit `sofi.toml` and `sofi.lock`; on another host, run `fetch`
before an offline build. `sofi remove lit` removes the direct dependency.
For local development set `path` instead of `version` in the
[configuration](../reference/sofi-toml.md).

## Configure npm registries

```toml
registry = "https://registry.npmjs.org/"

[registries.design]
url = "https://npm.example.org/components/"
scopes = ["@design"]

[dependencies]
"@design/buttons" = "^2"
```

Write `scopes` as an array, even for one scope. Keep the registry path and
trailing slash. Scope routes select a registry for matching packages; the
top-level URL handles other packages. Supply credentials
through `SOFI_REGISTRIES_DESIGN_TOKEN` for `design` or `SOFI_REGISTRY_TOKEN` for
the default registry. For HTTP Basic authentication use the corresponding
`_AUTH` variable with the encoded credentials. Use the OS trust store for
private certificate authorities. Never commit credentials.
