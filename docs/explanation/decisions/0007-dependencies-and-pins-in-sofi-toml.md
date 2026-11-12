# 0007: Libraries come from registries into a cache; `sofi.toml` holds dependencies and pins

- Status: accepted
- Date: 2026-11-12

## Context

A Rust project that uses sofi has no reason to run npm. Until now `sofi.toml` listed `[[gen]]` tables with `manifests` paths, which in practice pointed into `node_modules`, and the import map borrowed the library's own `package-lock.json`. Three sessions were walked through (a maud app with Shoelace from npmjs, a company kit from an internal registry, a local checkout of that kit) and compared with Cargo, Deno, pnpm, uv and importmap-rails.

## Options

- Keep reading `node_modules`: every user installs Node and npm for a Rust build, and `build.rs` depends on a directory cargo knows nothing about.
- `sofi.toml` plus a separate `sofi.lock`, as Cargo and uv do: two files to commit and keep in step, and a lock format of its own to version.
- One `sofi.toml` with `[dependencies]` written by the user and `[pins]` written by sofi.

## Decision

`[dependencies]` is keyed by the npm package name; the value is `{ version = "<npm range>", backend, output }` or `{ path = "../dir", backend, output }`, and the former `[[gen]]` keys fold into the entry. `[pins]` holds the exact version and integrity hash of every package of the resolved tree, direct and transitive: `"lit" = { version = "3.2.1", integrity = "sha512-..." }`. Only `sofi add`, `remove` and `update` write it; `sofi gen` and `build.rs` read pins and the cache and never the network. Packages download into `$XDG_CACHE_HOME/sofi`, else `~/.cache/sofi`.

One file wins because the user already commits it and the pins are small: custom element libraries have a handful of transitive packages, not hundreds. The integrity hash lives in the pin so that `sofi fetch` verifies a tarball without asking the registry for metadata first.

Resolution is npm semver with one version per package, the highest that satisfies every range, and a conflict is an error naming the ranges. The browser registers each custom element once, so two copies of a library would collide at runtime. `peerDependencies` count as dependencies, `optionalDependencies` are skipped, and a path dependency resolves as in Deno: the `dependencies` and `peerDependencies` of its `package.json` are roots of the same resolution as the registry entries, each asked by `<name>@<version> (path <dir>)`, and land in `[pins]`; its `package-lock.json` is not read. One resolution and one set of pins serve every dependency, so a path library and a registry package cannot pull two copies of one package, and a library needs no `npm install`.

## Consequences

A fresh clone needs `sofi fetch` before `cargo build`; the build script error names that command. Version ranges keep npm's meaning, since they are copied from library READMEs. Registry dependencies and `[pins]` land after path dependencies: a `version` entry is an error until then. `[overrides]` and a rewrite mode for assets are deferred.
