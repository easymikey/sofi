# Contributing

## Setup

```sh
brew install just
cargo install cargo-run-bin --locked
rustup toolchain install
just setup
```

- `rust-toolchain.toml` pins the stable toolchain, and `rustup toolchain install` installs it.
- Every other tool is pinned in `Cargo.toml` under `[workspace.metadata.bin]` and runs as `cargo bin <tool>`. `just setup` installs them into `.bin/` and installs the git hooks.

Libraries declare Rust 1.88 as their MSRV; executable packages declare Rust 1.100. Development uses the stable toolchain. `just msrv` checks each workspace member with its declared minimum.

## Checks

Each command lives once, as a `just` recipe (`just --list`). The git hooks (`prek.toml`) and CI call the same recipes; `just gate` runs the whole set.

| Stage | Runs |
|---|---|
| commit | whitespace, TOML and YAML checks, `just fmt-check`, `just spell` |
| commit message | `committed` (Conventional Commits) |
| push | `just lint`, `just test`, `just doc`, `just style`, `just unused-deps`, and `just deps` when a `Cargo.toml` or `Cargo.lock` changed |
| CI extra | `just check-backend leptos` and `just check-backend dioxus`, which build the framework test targets, and `just e2e-registry`, which runs sofi against a private Verdaccio in Docker (under Colima, `colima start` first) |
| weekly (CI) | `just audit`, `just msrv` |
| release (by hand) | `just release-check` |

A real word the spell check flags goes under `[default.extend-words]` in `typos.toml`.

## Commit messages

[Conventional Commits](https://www.conventionalcommits.org/): `type(scope): subject`, the subject in lower case and without a version number (`committed` does not check the last rule; review does). Types: `feat`, `fix`, `refactor`, `perf`, `docs`, `style`, `test`, `build`, `ci`, `chore`, `revert`. A breaking change takes `!` after the type or scope (`feat!: ...`) or a `BREAKING CHANGE:` footer.

The type does not decide the version: the maintainer picks the release level by hand.

## Code

- Production code does not panic; tests may `unwrap`.
- Nesting stays at depth 2 and functions take at most 4 parameters (`excessive-nesting-threshold`, `too-many-arguments-threshold` in the root `clippy.toml`): move deeper blocks into named functions and group parameters that belong together into a struct.
- Suppress a lint with `#[expect(lint, reason = "..")]`, never with a bare `#[allow]`.
- Every public item has rustdoc: a one-line summary, `# Errors` on functions that return `Result`, `# Examples` that use `?`.

## Docs

- `docs/` follows [Diátaxis](https://diataxis.fr): `tutorial/`, `how-to/`, `reference/`, `explanation/`. One type per page; start a page from the `_template.md` of its section.
- Document only what is implemented, in the same commit as the code. Code in a page comes from a compiled example or runs as a doctest.
- Language: English, active voice, one line per paragraph, one term per concept. Avoid "simply", "just" and "easily". No dashes in text the user sees in the program.

## Changelog

Write the changelog by hand under `## Unreleased` in the root `CHANGELOG.md`, in the same commit as the change. Groups: `Added`, `Changed`, `Fixed`, `Removed`; one line per change, starting with what the user types or sees. A breaking change goes in a first paragraph, `Breaking: ...`, with the steps to migrate.

## Releases

The workspace crates share one version, one changelog and one tag named `v<version>` until 1.0.

1. Prepare the changelog on `main`. For the first release, the manifests already declare 0.1.0 and the notes belong under `## 0.1.0`. For later releases, move the unreleased entries under the new version heading and leave an empty `## Unreleased` above it. Commit the notes.
2. Run `just release-check` and inspect the matching section with `just release-notes v<version>`. The notes command reads the changelog and can run before the tag exists.
3. For the first release, tag the approved commit locally with `git tag -a v0.1.0 -m v0.1.0`. For later releases, run `just release <level>` with `patch`, `minor` or `major` to bump the manifests, commit and tag locally.
4. After explicit maintainer agreement, run `just push-release` to push main and its release tag. Publish to crates.io with `just publish` only when the maintainer explicitly approves publication.
5. Once the maintainer approves the GitHub release, run `gh release create v<version> --verify-tag --notes "$(just release-notes v<version>)"`.
