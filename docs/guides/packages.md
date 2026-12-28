# Packages and vendoring

## Registry packages and offline cache

`sofi add` resolves the dependency tree, fetches tarballs, and writes exact versions and `sha512` integrity hashes to `sofi.lock` (when using `[package.metadata.sofi]` in `Cargo.toml`) or `[pins]` in `sofi.toml`:

```sh
sofi add '@shoelace-style/shoelace@^2' --config Cargo.toml
# or with standalone sofi.toml:
sofi add '@shoelace-style/shoelace@^2' --backend maud --output src/shoelace.rs
```

Commit your configuration (`Cargo.toml` + `sofi.lock`, or `sofi.toml`) and `Cargo.lock`. During online `cargo build` or `cargo run`, `build.rs` automatically fetches missing pinned packages via `sofi fetch` when `sofi-cli` is installed. For `--offline` builds, `CARGO_NET_OFFLINE=true` / `SOFI_OFFLINE=1` CI runs, or CLI-only workflows, populate `$XDG_CACHE_HOME/sofi` (`~/.cache/sofi`) beforehand:

```sh
sofi fetch --config Cargo.toml
sofi gen
sofi vendor static/vendor
```

In unbundled mode, `sofi sync --used` and `sofi vendor --used` copy reachable modules and configured assets. They read `package.json` from each source package to resolve imports but do not copy it by default. If a component fetches its own `package.json` at runtime, list `"package.json"` in its `assets`.

Skip `sofi vendor` if your app already loads and registers components through its own JavaScript build or [Cargo bundling](cargo-bundle.md).

## Local library folders

Pass a path starting with `.`, `/`, or `~` (or an existing directory beside `Cargo.toml` / `sofi.toml`) to add a local package with a `package.json` `customElements` field:

```sh
sofi add ../ui-kit --backend maud --output src/ui.rs
```

Sofi pins required runtime and peer dependencies from `package.json` in `sofi.lock` or `[pins]`. It skips optional peers for both local and registry packages and ignores the library's `package-lock.json`. Re-run `sofi gen` and `sofi vendor static/vendor` after rebuilding the library.

## Configure npm registries

Choose a registry for one npm scope with `set`. Choose a mirror for packages without a scope route with `default`.

```sh
sofi registry set @acme https://ui.example.com/npm/
sofi registry default https://npm.example.com/repository/npm-group/
```

Run `set` again with a different URL to move that scope. Other scopes keep their routes, including those sharing its previous registry. Scope routes apply to direct and transitive dependencies.

Both commands edit the active Sofi configuration or create `sofi.toml`. Pass `--config Cargo.toml` to write to `[package.metadata.sofi]` in Cargo metadata. Here is a standalone `sofi.toml` with both routes:

```toml
registry = "https://npm.example.com/repository/npm-group/"

[registries.acme]
url = "https://ui.example.com/npm/"
scopes = ["@acme"]

[dependencies."@acme/ui-kit"]
version = "^1"
backend = "maud"
output = "src/ui.rs"
```

You can also set `registry` on a scoped dependency to route its entire scope. Use one URL per scope across both forms. To replace a named registry's full scope list, use `sofi registry add NAME --url URL --scope @one --scope @two`.

Use the npm API endpoint of your registry. These are example URLs for common providers:

| Provider | Example command |
| --- | --- |
| Nexus group | `sofi registry default https://nexus.example.com/repository/npm-group/` |
| Verdaccio | `sofi registry default http://127.0.0.1:4873/` |
| GitLab Packages | `sofi registry set @acme https://gitlab.example.com/api/v4/projects/123/packages/npm/` |
| GitHub Packages | `sofi registry set @acme https://npm.pkg.github.com/` |

Sofi requires `dist.integrity` to resolve a release. Some GitLab npm endpoints return only `dist.shasum`. If Sofi reports a release with only a legacy shasum, use an npm mirror that provides `dist.integrity`.

In `Cargo.toml`, put the default URL under `[package.metadata.sofi]` and dependency entries under `[package.metadata.sofi.dependencies]`. Use one configuration location per project.

After editing the dependency list by hand, run `sofi update` to resolve versions and write the pins:

```sh
sofi update
sofi gen
sofi vendor static/vendor
```

If a registry allows anonymous reads, you can configure it in TOML without an auth token or an `.npmrc` file.

### Routes and credentials without `.npmrc`

For each package, Sofi checks the following routes in order:

1. The scope route declared in TOML, then the scope route from `.npmrc`.
2. The default registry from TOML, then the default registry from `.npmrc`.
3. The public npm registry (`https://registry.npmjs.org/`).

`sofi add --registry` writes the route to `.npmrc` when scope routes live there. If TOML already routes that scope, use its configured URL.

For registries that require authentication, pass credentials via environment variables without creating `.npmrc`:

- **Default `registry`:** set `SOFI_REGISTRY_TOKEN` (`Authorization: Bearer <token>`) or `SOFI_REGISTRY_AUTH` (`Authorization: Basic ...`, accepting either `user:password` or Base64).
- **Named `[registries.<name>]`:** set `SOFI_REGISTRIES_<NAME>_TOKEN` or `SOFI_REGISTRIES_<NAME>_AUTH`, where `<NAME>` uppercases ASCII letters and replaces non-alphanumeric characters (such as `-`) with `_` (for example, `acme-npm` -> `SOFI_REGISTRIES_ACME_NPM_TOKEN`).

Sofi binds each credential strictly to the target registry's host, port, and path prefix and never sends `Authorization` headers to other hosts or across redirects.

Existing `.npmrc` files next to your configuration remain supported as a fallback (`:_authToken`, `:_auth`, and `:username` + `:_password`, with `${VAR}` substitution):

```ini
//ui.example.com/npm/:_authToken=${NPM_TOKEN}
```

### Corporate TLS certificates

Sofi verifies npm registries against the operating system's certificate trust settings. If a registry uses a company certificate authority, install the organization-provided CA in the system trust store.

When a registry requires an exception, pass `--no-strict-ssl` to `sofi registry set` or `sofi registry add`. The exception applies to every scope and the default using that URL. A nested registry with its own URL keeps its certificate policy. Sofi declines redirects for unverified requests and verifies tarballs hosted outside the originating registry.

`sofi registry set` preserves the destination's TLS policy when the flag is omitted. To restore verification, remove `strict-ssl = false` from all entries for that URL.

For npm itself, `strict-ssl=false` in `.npmrc` disables certificate verification. Sofi ignores this setting.

## Bundles, autoloaders, and plain scripts

| Setup | `sofi.toml` entry | Behaviour |
| --- | --- | --- |
| Standalone bundle | `loader = "bundle", bundle = "dist/ui.min.js", assets = ["dist/ui.min.js.map"]` | Omits import map; `sofi vendor` copies only the bundle (and optional `.map`) |
| Autoloader | `loader = "bundle"` | Omits import map; `sofi vendor` copies package files for the autoloader script |
| Plain JS script | `"htmx.org" = "^2.0.0"` | No `customElements` manifest; `sofi gen` skips it, `sofi vendor` copies it |

Load bundles, autoloaders, and plain scripts with a normal `<script>` tag pointing into `/vendor/<name>@<version>/...` (or via `ui::scripts_markup()` in Cargo builds).

## Updating and diffing

```sh
sofi update                        # move pins within [dependencies] ranges and print element diffs
sofi diff old.json new.json        # compare two manifests (exits 1 on major changes)
sofi gen --check                   # verify generated Rust matches configuration in CI
```
