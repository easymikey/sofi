# CLI

This page is generated from the clap definitions of `sofi`; `just cli-docs` writes it again and `sofi <command> --help` shows the same text. See [sofi.toml](sofi-toml.md) for `[dependencies]` keys, [exit codes](errors.md) for command results.

## `sofi`

Build typed Maud bindings and browser bundles from Web Components.

```text
Usage: sofi [OPTIONS] <COMMAND>
```

**Commands**

- [`sofi init`](#sofi-init): Initialize sofi.toml, optionally adding an npm package or a local directory
- [`sofi add`](#sofi-add): Add or change a dependency, pin its tree and populate the cache
- [`sofi remove`](#sofi-remove): Remove a dependency and prune its unreferenced pins
- [`sofi update`](#sofi-update): Resolve newer versions within the configured ranges and report element changes
- [`sofi fetch`](#sofi-fetch): Download and verify missing packages from sofi.lock
- [`sofi build`](#sofi-build): Generate Maud bindings and bundled browser assets
- [`sofi why`](#sofi-why): Explain dependency chains using registry metadata only

**Options**

- `-q, --quiet`: Suppress progress and normal status messages
- `-v, --verbose`: Show registry and cache activity
- `--color <WHEN>`: Control the color of diagnostics Default: `auto`.
  - `auto`:
  - `always`:
  - `never`:

## `sofi init`

Initialize sofi.toml, optionally adding an npm package or a local directory

```text
Usage: sofi init [OPTIONS] [SPEC]
```

**Arguments**

- `[SPEC]`: Package name, name@range or local directory

**Options**

- `--config <PATH>`: Standalone project settings; the lockfile is always the sibling sofi.lock Default: `sofi.toml`.
- `--registry <URL>`: Route the package scope to this registry, or set the default for unscoped packages

## `sofi add`

Add or change a dependency, pin its tree and populate the cache

```text
Usage: sofi add [OPTIONS] <SPEC>
```

**Arguments**

- `<SPEC>`: Package name, name@range or local directory

**Options**

- `--accept-tarball-change`: Accept a changed integrity digest for an already pinned version
- `--config <PATH>`: Standalone project settings; the lockfile is always the sibling sofi.lock Default: `sofi.toml`.
- `--registry <URL>`: Route the package scope to this registry, or set the default for unscoped packages

## `sofi remove`

Remove a dependency and prune its unreferenced pins

```text
Usage: sofi remove [OPTIONS] <NAME>
```

**Arguments**

- `<NAME>`: Direct dependency to remove

**Options**

- `--config <PATH>`: Standalone project settings; the lockfile is always the sibling sofi.lock Default: `sofi.toml`.

## `sofi update`

Resolve newer versions within the configured ranges and report element changes

```text
Usage: sofi update [OPTIONS] [NAME]...
```

**Arguments**

- `[NAME]...`: Packages whose dependency trees to update (default: all)

**Options**

- `--dry-run`: Report available updates, including versions outside the ranges, without downloading archives or writing files
- `--accept-tarball-change`: Accept a changed integrity digest for an already pinned version
- `--config <PATH>`: Standalone project settings; the lockfile is always the sibling sofi.lock Default: `sofi.toml`.

## `sofi fetch`

Download and verify missing packages from sofi.lock

```text
Usage: sofi fetch [OPTIONS]
```

**Options**

- `--config <PATH>`: Standalone project settings; the lockfile is always the sibling sofi.lock Default: `sofi.toml`.

## `sofi build`

Generate Maud bindings and bundled browser assets

```text
Usage: sofi build [OPTIONS]
```

**Options**

- `--workspace <WORKSPACE>`: Project directory containing sofi.toml Default: `.`.
- `--out-dir <DIR>`: Destination for the generated module and sofi-assets (default: `OUT_DIR` or \<workspace>/sofi-out)
- `--emit-cargo-rerun`: Print build-script watch directives and warnings to stdout
- `--check`: Compare generated files without writing to the destination; exit 1 on drift
- `--axum`: Generate the Axum assets router
- `--offline`: Fail on an uncached pin instead of contacting the registry

## `sofi why`

Explain dependency chains using registry metadata only

```text
Usage: sofi why [OPTIONS] <PACKAGE>
```

**Arguments**

- `<PACKAGE>`: Package to locate in the dependency tree

**Options**

- `--config <PATH>`: Standalone project settings; the lockfile is always the sibling sofi.lock Default: `sofi.toml`.
