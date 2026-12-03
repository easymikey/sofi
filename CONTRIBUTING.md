# Contributing

Bug fixes, documentation improvements, and small cleanups can go straight to a pull request. Open an issue first before changing the public API, CLI flags, `sofi.toml` schema, or adding a backend.

To report a bug, use the [bug report template](.github/ISSUE_TEMPLATE/bug_report.yml).

## Architecture and design goals

The workspace layers flow in one direction:

- `sofi-types`: internal shared types.
- `sofi`: the `build.rs` codegen library.
- `sofi-core`: pure CLI core using `core` and `alloc`, with no filesystem, network, clock, or terminal crates (verified by [tests/architecture.rs](tests/architecture.rs)).
- `sofi-cli`: thin I/O shell around `sofi-core`.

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
- Library crates target MSRV `1.88`, and the CLI and test packages target `1.100`. CI checks each workspace member against its minimum Rust version.

## Verifying changes

Before opening a pull request, run the full local check suite from the workspace root:

```sh
just check
```

`just check` runs formatting, spelling, lints, tests, and documentation checks. While iterating locally, run the targeted suite for your change:

- `just test <filter>` (for example `just test registry` or `just test -p sofi-core`) runs fast unit and integration tests without `trybuild` or doctests.
- `cargo test -p sofi-tests --all-features --locked` verifies the generator API, output, and diagnostics.
- `cargo test -p sofi-compile-tests --features maud --locked` compiles generated bindings in a consumer crate (replace `maud` with `leptos` or `dioxus` to check another backend).
- Follow the [Lit example](examples/lit/README.md) for a browser smoke check.

When updating outputs or CLI definitions:

- Review `insta` snapshot diffs carefully, and set `INSTA_UPDATE=always` only when updating snapshots intentionally.
- Run `just cli-docs` whenever `clap` definitions or help text change so [docs/reference/cli.md](docs/reference/cli.md) stays up to date.

## Commit messages

Write [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) in English with `type(scope): subject` and a lowercase subject, such as `fix(cli): resolve declarations for module entries`.

- Allowed types: `feat`, `fix`, `refactor`, `perf`, `docs`, `style`, `test`, `build`, `ci`, `chore`, `revert`.
- Mark breaking changes with `!` or a `BREAKING CHANGE:` footer.
- Keep commits atomic: every commit in a pull request branch must build, pass tests, and pass `committed` ([ci.yml](.github/workflows/ci.yml) checks `origin/main..HEAD`).
- Separate refactors from feature changes and clean up `WIP` or `fixup` commits with `git rebase -i`.

## Code

- Keep nesting shallow (depth 2) and functions to at most 4 parameters (`excessive-nesting-threshold` and `too-many-arguments-threshold` in [clippy.toml](clippy.toml)).
- Suppress lints only with `#[expect(lint, reason = "..")]`, never with `#[allow]`.
- Document every public item with rustdoc: a one-line summary, `# Errors` on functions returning `Result`, and `# Examples` using `?`.

## Docs

- Place user guides under `docs/guides/` and reference tables under `docs/reference/`, and link new pages from `docs/index.md`.
- Document only implemented behavior in the same commit as the code. Code snippets in docs must come from a compiled example or run as a doctest.
- Write in English using active voice, one line per paragraph, and one term per concept. Avoid "simply", "just", and "easily", and avoid dashes in user-facing program output.

## Changelog

For a user-visible change, add an entry under `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md) in the same commit:

- Group entries under `Breaking`, `Features`, or `Fixes` using `- **scope:** summary`.
- Include migration steps in `Breaking` entries.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in sofi is dual-licensed under the [Apache License, Version 2.0](LICENSE-APACHE) and [MIT License](LICENSE-MIT), without additional terms or conditions.
