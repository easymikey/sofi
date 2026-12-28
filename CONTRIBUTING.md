# Contributing

Bug fixes, documentation improvements, and small cleanups can go straight to a pull request. Open an issue first before changing the public API, CLI flags, `sofi.toml` schema, or adding a backend.

To report a bug, use the [bug report template](.github/ISSUE_TEMPLATE/bug_report.yml).

## Architecture and design goals

The workspace layers flow in one direction:

- `sofi-types`: internal shared types.
- `sofi-macros`: procedural macros for typed Maud templates, local components and HTMX.
- `sofi-codegen`: the prepared element model, sealed backends and pure Rust emitters. `PreparedModule::emit` takes resolved inputs and returns generated files in memory. Script registration and embedded asset helpers also work without the `engine` feature. Publish it after `sofi-types` and before `sofi`.
- `sofi`: the `build.rs` facade. It parses manifests, resolves imports, prepares modules and places the generated files. Its `files/{bounded,output,stage,watch}.rs` adapters own bounded input reads, managed output checks, staged writes and Cargo watch paths, and `build_host.rs` / `cli_build.rs` handle environment access, Cargo output and `rustfmt`.
- `sofi-core`: pure CLI core using `core` and `alloc`, with no filesystem, network, clock, or terminal crates.
- `sofi-cli`: thin I/O shell around `sofi-core`.

The unpublished [`sofi-test-common`](tests/common) crate provides shared fixtures, including the local HTTP server. Add it only as a dev-dependency. Use `sofi_test_common::fixture` for on-disk fixtures in unit and integration tests.

[Architecture tests](tests/architecture.rs) check the core's workspace dependencies, reject lint suppressions in handwritten sources and compare shell Clippy settings against the root policy.

Follow these design rules across all crates:

- Deterministic output and value flow: use `BTreeMap` and `BTreeSet` instead of `HashMap` and `HashSet`, and build collections with iterators (`collect`, `map`, `fold`) instead of mutation. [clippy.toml](clippy.toml) enforces these rules.
- Error handling: production code returns typed `thiserror` errors and never panics; tests may `unwrap` and `assert!`.

## Setup

Install `rustup` and [`just`](https://github.com/casey/just), then run these commands from the workspace root:

```sh
cargo install cargo-run-bin --locked
rustup toolchain install
just setup
```

- [rust-toolchain.toml](rust-toolchain.toml) pins the Rust toolchain, components, and targets.
- `just setup` installs the tools pinned in `Cargo.toml` into `.bin/` and configures the Git hooks in [prek.toml](prek.toml).
- Workspace crates target MSRV `1.96`. CI checks each workspace member against its minimum Rust version.

## Verifying changes

Before opening a pull request, run the full local check suite from the workspace root:

```sh
just check
```

`just check` runs formatting, spelling, lints, tests, and documentation checks. While iterating locally, run the targeted suite for your change:

- `just test-consumer` fetches locked dependencies, generates a fresh app with `sofi new`, then runs the app's tests and the README example offline.
- `just features` checks each feature combination in isolation across the workspace with `cargo-hack`.
- `just test <filter>` (for example `just test registry` or `just test -p sofi-core`) runs fast unit and integration tests without `trybuild` or doctests.
- `cargo test -p sofi-tests --all-features --locked` verifies the generator API, output, and diagnostics.
- `cargo test -p sofi-compile-tests --features maud --locked` compiles generated bindings in a consumer crate (replace `maud` with `leptos` or `dioxus` to check another backend).
- Follow the [Lit example](examples/lit/README.md) for a browser smoke check.

To speed up clean builds, this workspace uses Cargo's default `opt-level = 0` for build scripts and procedural macros in the dev and test profiles. If you repeatedly regenerate the full kits in `sofi-compile-tests`, set `CARGO_PROFILE_DEV_BUILD_OVERRIDE_OPT_LEVEL=2` locally to trade a slower first build for faster regeneration.

When updating outputs or CLI definitions:

- Review `insta` snapshot diffs carefully, and set `INSTA_UPDATE=always` only when updating snapshots intentionally.
- Run `just cli-docs` whenever `clap` definitions, help text, or diagnostic entries change so [docs/reference/cli.md](docs/reference/cli.md) and [docs/diagnostics/index.md](docs/diagnostics/index.md) stay up to date. Update [docs/reference/errors.md](docs/reference/errors.md) when changing exit codes or JSON output schemas.

## Pull request titles

Pull requests squash-merge into `main` using the pull request title. Write [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) titles in English with `type(scope): subject` and a lowercase subject, such as `fix(cli): resolve declarations for module entries`:

- Allowed types: `feat`, `fix`, `refactor`, `perf`, `docs`, `style`, `test`, `build`, `ci`, `chore`, `revert`.
- Mark breaking changes with `!`, such as `feat!: raise workspace MSRV to 1.96`.
- Keep `title (#PR)` within 72 characters ([ci.yml](.github/workflows/ci.yml) validates the squash-merge title with `committed`).

## Code

- Name modules for their responsibility and types for the concepts they represent. Check how a name reads at the call site before adding a prefix or alias.
- Import items explicitly at module scope, including in tests. Use `crate::` for internal paths, not `super::` or `use crate::module::*`. Paths emitted for consumers follow the consumer's module layout.
- Keep nesting shallow (depth 2) and functions to at most 4 parameters (`excessive-nesting-threshold` and `too-many-arguments-threshold` in [clippy.toml](clippy.toml)).
- Keep handwritten sources free of `#[allow]` and `#[expect]`. Shell Clippy configurations may omit only the system calls listed for them in the architecture tests.
- Document every public item with rustdoc: a one-line summary, `# Errors` on functions returning `Result`, and `# Examples` using `?`.

## Docs

- Place user guides under `docs/guides/` and reference tables under `docs/reference/`, and link new pages from `docs/index.md`.
- Document only implemented behavior in the same commit as the code. Code snippets in docs must come from a compiled example or run as a doctest.
- Write in English using active voice, one line per paragraph, and one term per concept. Avoid "simply", "just", and "easily", and avoid dashes in user-facing program output.

## Changelog

For a user-visible change, add an entry under `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md) in the same commit:

- Group entries under `Breaking`, `Features`, or `Fixes` using `- **scope:** summary`.
- Include migration steps in `Breaking` entries.

## Preparing a crate release

Each published crate owns its version in its `Cargo.toml`. Workspace dependencies use compatible version requirements, not exact pins. For a release spanning all packages, publish `sofi-types` first, then `sofi-codegen`, `sofi-core` and `sofi-macros` in any order. Publish `sofi` before `sofi-cli`. Before tagging each consumer, check that its dependency requirements exclude versions missing required features or APIs. In particular, the original `v0.5.0` packages do not provide the new feature split or `sofi::VERSION`. Mark unpublished workspace members with both `publish = false` and `package.metadata.release.release = false`.

1. Run `just release-check` on `main`. Preview one version change with `just release sofi-cli patch`, replacing the package and level as needed. This runs the version step of the pinned cargo-release without writing files.
2. Move only that crate's notes out of `Unreleased` into a dated section named for its tag, `<package>-v<version>`. Commit the changelog separately. The old `v<version>` tags cover the whole workspace.
3. From a clean `main`, `just release sofi-cli patch execute` asks for confirmation before updating the selected version, workspace dependency requirements and lockfile. It creates a local commit and a package-specific tag. It may read the registry index but never publishes or pushes.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in sofi is dual-licensed under the [Apache License, Version 2.0](LICENSE-APACHE) and [MIT License](LICENSE-MIT), without additional terms or conditions.
