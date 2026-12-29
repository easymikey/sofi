# `sofi.toml` configuration

Paths are relative to the configuration file. This example assumes the directory
layout of [Lit + HTMX](../../examples/lit-htmx/).

```toml
registry = "https://registry.npmjs.org/"

[dependencies]
"@example/ui" = { path = "../lit/ui", only = ["my-*"] }
"htmx.org" = "^2.0.11"

[build]
scan = ["src", "templates"]
minify_css = true
data-attributes = ["data-id", "data-confirm"]

[build.budget]
js = "150 KB"
css = 32768
```

## Dependencies

Use a package name as the key. A string is a version range. In a table choose
either `version` or a local `path`. To route one scoped dependency, set `registry`
on its version entry. For shared routes see [registries](../guides/packages.md).

Declaration order matters for scripts and the CSS cascade. For example, put
`"htmx.org"` before `htmx-ext-sse` so HTMX loads before its extension. `sofi add`
appends a new package or updates one in place. `sofi remove` preserves the
order of the remaining entries.

| Key | Purpose |
| --- | --- |
| `only`, `except` | Include or exclude tag globs. The patterns match the original tags. |
| `types` | Locate TypeScript declarations in a nonstandard directory. |
| `strip-prefix` | Remove a literal prefix from Rust names, keeping the original tag in templates. |
| `tokens` | Read CSS custom properties from the listed files. |
| `assets` | Include package files or directories, for example `["dist/theme.css"]`. |
| `bundle` | Select a prebuilt `.min.js` script. Only its matching source map can accompany it. |

## Build and delivery

`build.url-prefix` sets the URL prefix for served assets and defaults to `/vendor`.
Use `build.scan` to include additional Rust sources and HTML templates. `build.module`
names the generated module file in Cargo's `OUT_DIR` (`ui.rs` by default). In strict
templates, `build.data-attributes` lists the exact allowed `data-*` names. Omit it for
unrestricted names or use `[]` to reject all of them.

`build.minify_css` requests native CSS minification. For an embedded build enable the
`minify-css` feature. `build.budget` values accept byte counts or sizes with units.
The [build guide](../guides/cargo-bundle.md) explains how to serve the output.

## Lockfile

Commit `sofi.lock` alongside `sofi.toml`. The lockfile starts with `version = 1`;
`[pins]` records each exact version and integrity digest. Inline pins are rejected.
Run `sofi update --dry-run` to review changes.
