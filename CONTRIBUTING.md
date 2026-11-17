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

Every crate shares one version, one changelog and one tag `v<version>` until 1.0. Releases are made by hand:

1. `just release-check` runs the MSRV build, the docs, every feature alone and the full dependency check.
2. `just release <level>` (`patch`, `minor` or `major`) bumps the version, renames `## Unreleased` to `## <version> (<date>)`, commits `chore: release` and tags. It asks before it writes and changes nothing outside the local repository.
3. After the maintainer agrees: `just push-release`, then `just publish`.
4. `gh release create v<version> --verify-tag --notes "$(just release-notes v<version>)"` makes the GitHub release from the changelog section.
