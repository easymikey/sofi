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

Skip `sofi vendor` if your app already loads and registers the components through its JavaScript build.

## Local library folders

Pass a path starting with `.`, `/`, or `~` (or an existing directory beside `sofi.toml`) to add a local package with a `package.json` `customElements` field:

```sh
sofi add ../ui-kit --backend maud --output src/ui.rs
```

sofi reads `package.json` (`dependencies` and `peerDependencies`, ignoring `package-lock.json`) and pins transitive packages in `[pins]`. Re-run `sofi gen` and `sofi vendor static/vendor` after rebuilding the library.

## Configure npm registries

Set a top-level `registry` in `sofi.toml` to use a company mirror for packages without a scope route. Name a registry and list its scopes to route those packages separately.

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

A scope route applies to direct and transitive dependencies. You can also set `registry` on a scoped dependency to route its entire scope. Use one URL per scope across both forms.

Use these commands to write the same registry routes.

```sh
sofi registry default https://npm.example.com/repository/npm-group/
sofi registry add acme --url https://ui.example.com/npm/ --scope @acme
```

`sofi registry default` updates only the default registry URL. It preserves the pins and scope routes.

Repeat `--scope` to send more scopes to the registry. Run the command again with the same name to replace its URL and scopes.

Both commands edit the active Sofi configuration or create `sofi.toml`. Pass `--config Cargo.toml` to write to Cargo metadata.

Use the npm endpoint of your registry. These are example URLs for common providers.

| Provider | Example command |
| --- | --- |
| Nexus group | `sofi registry default https://nexus.example.com/repository/npm-group/` |
| Verdaccio | `sofi registry default http://127.0.0.1:4873/` |
| GitLab Packages | `sofi registry add gitlab --url https://gitlab.example.com/api/v4/projects/123/packages/npm/ --scope @acme` |
| GitHub Packages | `sofi registry add github --url https://npm.pkg.github.com/ --scope @acme` |

Use your namespace for GitLab and GitHub Packages. Configure any token required by the endpoint in `.npmrc` as shown below.

Sofi requires `dist.integrity` to resolve a release. Some GitLab npm endpoints return only `dist.shasum`. For those packages, use an npm mirror that provides `dist.integrity`.

In `Cargo.toml`, put the default URL under `[package.metadata.sofi]` and dependency entries under `[package.metadata.sofi.dependencies]`. Use one configuration location per project.

After editing the dependency list by hand, run `sofi update` to resolve versions and write the pins.

```sh
sofi update
sofi gen
sofi vendor static/vendor
```

If a registry allows anonymous reads, you can configure it in TOML without an auth token or an `.npmrc` file.

### Routes and credentials in `.npmrc`

For each package, Sofi checks the following routes in order:

1. The scope route declared in TOML, then the scope route from `.npmrc`.
2. The default registry from TOML, then the default registry from `.npmrc`.
3. The public npm registry.

For projects that keep scope routes in `.npmrc`, `sofi add --registry` writes the route there. If TOML already routes that scope, use its configured URL.

For registries that require authentication, add the token reference to `.npmrc` beside your Sofi configuration and supply the token through your environment.

```ini
//ui.example.com/npm/:_authToken=${NPM_TOKEN}
```

### Corporate TLS certificates

Sofi verifies npm registries against the operating system's certificate trust settings. If a registry uses a company certificate authority, install the organization-provided CA in the system trust store.

For a named registry that requires an exception, set `strict-ssl = false` in its TOML entry or pass `--no-strict-ssl` to `sofi registry add`. The exception covers HTTPS requests within the configured registry URL, including tarballs hosted there. Sofi declines redirects for those requests and verifies tarballs hosted elsewhere.

To restore verification, remove the setting or run the add command again without the flag.

For npm itself, `strict-ssl=false` in `.npmrc` disables certificate verification. Sofi ignores this setting.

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
