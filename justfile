# list recipes
default:
    @just --list

# every check of the commit and push stages
gate: fmt-check spell lint style test doc deps audit unused-deps msrv

# install git hooks and pinned tools, once after clone
setup:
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
    SOFI_BLESS=1 cargo test -q -p sofi-cli --test it cli_docs::tests::the_cli_reference
    mkdir -p target/dist/completions
    for shell in bash zsh fish; do cargo run -q -p sofi-cli -- completions "$shell" > "target/dist/completions/sofi.$shell"; done
    cargo run -q -p sofi-cli -- man --dir target/dist/man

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
    cargo bin cargo-hack check --rust-version --workspace --all-features --locked

# release checks
release-check: msrv doc
    cargo bin cargo-hack check --each-feature --no-dev-deps
    cargo bin cargo-deny --config .config/deny.toml check

# bump, commit and tag locally; asks [y/N]
release level:
    cargo bin cargo-release {{level}} --workspace --exclude sofi-tests --exclude sofi-compile-tests --execute --no-push --no-publish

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
