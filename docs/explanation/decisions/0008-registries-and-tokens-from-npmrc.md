# 0008: Registries and tokens come from `.npmrc` only

- Status: accepted
- Date: 2026-11-12

## Context

A company kit such as `@acme/ui-kit` lives on an internal registry behind a token, and its transitive `@acme/icons` must come from the same registry. npm packages do not record where their dependencies come from, so a per-dependency registry URL covers only the top package; the transitive ones would go to npmjs and fail, or hit a squatted public name. Two designs proposed `[registries.<name>]` tables in `sofi.toml` with `scopes`, a `sofi login` command writing `~/.config/sofi/credentials.toml`, `SOFI_REGISTRY_<NAME>_TOKEN` variables, and `.npmrc` as a last fallback.

## Options

- sofi's own registry tables, credentials file and environment variables, with `.npmrc` as fallback: four places to look, three formats to document, and a token store to protect.
- `.npmrc` only, project file then `~/.npmrc`, as npm and pnpm read it.

## Decision

Registries and tokens come from `.npmrc` and nowhere else: `registry=`, `@scope:registry=URL` and `//host/:_authToken=...` with `${VAR}` interpolation. Scope routing applies to transitive packages, and a token goes only to its own host. `sofi add --registry URL` appends the scope line to the project `.npmrc` and never a token. There is no `sofi login` and no sofi environment variable; `SOFI_CACHE` went too, and tests pass the cache directory explicitly. A refused request or an unknown private scope prints the exact lines to add.

`.npmrc` wins because every company user who publishes a kit already has it, so the first-day 401 disappears, and sofi adds no second place where a token can leak.

## Consequences

sofi depends on another tool's file format, limited to the four line kinds above. A token in `~/.npmrc` is used without a prompt; the error on a refused request names the file. Mirrors and CI tokens are configured as for npm, through `${VAR}` in `.npmrc`.
