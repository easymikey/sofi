# list recipes
default:
    @just --list

# every check of the commit and push stages
gate: fmt-check spell lint style test doc deps audit unused-deps msrv

# install git hooks and pinned tools, once after clone
setup:
    test -f Cargo.lock || cargo generate-lockfile
    cargo bin --install
    cargo bin prek install --hook-type pre-commit --hook-type commit-msg --hook-type pre-push

# keeps each manifest's table order and blank-line groups as written
sort_flags := "--workspace --grouped --no-format --order package,bin,test,features,package.metadata.docs.rs,dependencies,dev-dependencies,build-dependencies,package.metadata.cargo-machete,lints"

# format the code
fmt:
    cargo fmt
    cargo bin cargo-sort {{sort_flags}}

# check formatting
fmt-check:
    cargo fmt --check
    cargo bin cargo-sort {{sort_flags}} --check

# check spelling
spell:
    cargo bin typos --config .config/typos.toml

# run clippy; a second run bans asserts outside tests
lint:
    cargo clippy --workspace --exclude sofi-compile-tests --all-targets --all-features --locked -- -D warnings
    cargo clippy --workspace --exclude sofi-compile-tests --lib --bins --all-features --locked -- -D clippy::disallowed_macros
    cargo clippy -p sofi-compile-tests --all-targets --all-features --locked -- -D warnings

# run tests and doctests
test:
    cargo bin cargo-nextest run --workspace --exclude sofi-compile-tests --all-features --locked --no-tests=warn
    cargo test --doc --workspace --exclude sofi-compile-tests --all-features --locked
    cargo bin cargo-nextest run -p sofi-compile-tests --features maud --test compile_fail --locked

# build the docs, rustdoc warnings are errors
doc:
    RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --workspace --exclude sofi-cli --exclude sofi-compile-tests --all-features --locked

# write docs/reference/cli.md again from the clap definitions, then the completions and man pages of a release under target/dist
cli-docs:
    #!/usr/bin/env bash
    set -euo pipefail
    SOFI_BLESS=1 cargo test -q -p sofi-cli --test it cli_docs::tests::the_cli_reference
    sofi() { cargo run -q -p sofi-cli -- "$@"; }
    mkdir -p target/dist/completions target/dist/man
    for shell in bash zsh fish; do sofi completions "$shell" > "target/dist/completions/sofi.$shell"; done
    sofi man > target/dist/man/sofi.1
    sofi --help | awk '/^Commands:/ { on = 1; next } /^$/ { on = 0 } on && $1 != "help" { print $1 }' |
        while read -r command; do sofi man "$command" > "target/dist/man/sofi-$command.1"; done

# check what clippy cannot (scripts/style.sh)
style:
    sh scripts/style.sh

# licenses, bans, sources; runs when Cargo files change
deps:
    cargo bin cargo-deny --config .config/deny.toml check licenses bans sources

# find unused dependencies
unused-deps:
    cargo bin cargo-machete

# lint and test the generated code of one backend (dioxus or leptos); not in `gate`
check-backend backend:
    cargo clippy -p sofi-compile-tests --features {{backend}} --all-targets --locked -- -D warnings
    cargo bin cargo-nextest run -p sofi-compile-tests --features {{backend}} --locked

# run sofi against a private Verdaccio in Docker; slow, so not in `gate`
e2e-registry:
    sh scripts/e2e-registry.sh

# check advisories
audit:
    cargo bin cargo-deny --config .config/deny.toml check advisories

# build with the MSRV from Cargo.toml
msrv:
    #!/usr/bin/env bash
    set -euo pipefail
    stable_version="$(rustup run stable rustc --version | awk '{print $2}')"
    cargo metadata --no-deps --format-version 1 | jq -r '.workspace_members as $members | .packages[] | select(.id as $id | $members | index($id)) | select(.rust_version != null) | [.name, .rust_version] | @tsv' | while IFS=$'\t' read -r package version; do
        case "$stable_version" in
            "$version"|"$version".*) toolchain=stable ;;
            *) toolchain="$version"; rustup toolchain install "$toolchain" --profile minimal ;;
        esac
        cargo "+$toolchain" check -p "$package" --locked --all-features
    done

# release checks
release-check: msrv doc
    cargo bin cargo-hack check --each-feature --no-dev-deps
    cargo bin cargo-deny --config .config/deny.toml check

# bump, commit and tag locally; asks [y/N]
release level:
    cargo bin cargo-release {{level}} --workspace --execute --no-push --no-publish

# publish every crate; only after an explicit yes
publish:
    cargo publish --workspace

# push main, then the tag alone; after an explicit yes
push-release:
    git push origin main
    git push origin "refs/tags/$(git describe --tags --exact-match)"

# changelog section of a tag
release-notes tag:
    cargo bin parse-changelog CHANGELOG.md {{ trim_start_match(tag, "v") }}

# serve the lit example, rendered by the generated maud code; prints the URL
demo:
    cargo run -q -p sofi-cli -- fetch --config examples/lit/sofi.toml
    cargo run -q -p sofi-cli -- vendor examples/lit/static/vendor --config examples/lit/sofi.toml
    cargo run -q --manifest-path examples/lit/Cargo.toml
