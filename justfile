[private]
default:
    @just --list --unsorted

# keeps each manifest's table order and blank-line groups as written
sort_flags := "--workspace --grouped --no-format --order package,bin,test,features,package.metadata.docs.rs,dependencies,dev-dependencies,build-dependencies,package.metadata.cargo-machete,lints"

# install git hooks and pinned tools, once after clone
setup:
    cargo bin --install
    cargo bin prek install --hook-type pre-commit --hook-type pre-push

# run all local checks required before a pull request
check: fmt-check spell lint test-all doc deps

# format the code
fmt:
    cargo fmt
    cargo bin cargo-sort {{ sort_flags }}

# check formatting
fmt-check:
    cargo fmt --check
    cargo bin cargo-sort {{ sort_flags }} --check

# check spelling
spell:
    cargo bin typos --config .config/typos.toml

# run clippy across the workspace
lint:
    cargo clippy --workspace --exclude sofi-compile-tests --all-targets --all-features --locked -- -D warnings
    cargo clippy -p sofi-compile-tests --all-targets --all-features --locked -- -D warnings

# run fast unit and integration tests (optional filter, e.g. `just test registry` or `just test -p sofi-core`)
test *filter:
    cargo bin cargo-nextest run --workspace --exclude sofi-compile-tests --all-features --locked --no-tests=warn -E 'not binary(compile_fail)' {{ filter }}

# run the full test suite including doctests, generated consumer tests, and trybuild
test-all: test-workspace test-compile

# run workspace tests, doctests, and generated consumer tests
test-workspace: test-consumer
    CARGO_ALIAS_NEXTEST="bin cargo-nextest" cargo bin cargo-insta test --workspace --exclude sofi-compile-tests --all-features --test-runner nextest --dnd --unreferenced=reject --check
    cargo test --doc --workspace --exclude sofi-compile-tests --all-features --locked

# compile generated bindings across backends and verify trybuild compile-fail guarantees
test-compile:
    cargo bin cargo-nextest run -p sofi-compile-tests --lib --all-features --locked
    cargo bin cargo-nextest run -p sofi-compile-tests --no-default-features --features maud --test compile_fail --locked

# run the standalone starter against this checkout and the locked dependency cache
test-consumer:
    cargo fetch --locked
    cargo bin cargo-nextest run -p sofi-cli --test consumer --locked --run-ignored only

# build the docs, rustdoc warnings are errors
doc:
    RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --workspace --exclude sofi-cli --exclude sofi-compile-tests --all-features --locked

# regenerate docs/reference/cli.md from the clap definitions
cli-docs:
    SOFI_BLESS=1 cargo test -q -p sofi-cli --test it cli_docs::tests::the_cli_reference

# check minimal Maud consumers without compiling them
check-features: _maud-runtime _maud-build _maud-tests

# Host proc macros may use syn/full even when the target does not.
tree := "cargo tree --locked --no-default-features --prefix none --format '{lib} {f}'"
target := tree + ' --edges normal,no-proc-macro -p sofi --features'

_maud-runtime graph=(shell(target + ' maud-macro')):
    {{ assert(graph == 'sofi maud-macro', 'unexpected Maud runtime dependencies: ' + graph) }}

_maud-build graph=(shell(target + ' axum,maud')):
    {{ assert(graph !~ '(?m)^(clap|clap_builder|clap_complete|clap_derive|similar|prettyplease) ', 'unexpected CLI or formatting dependency') }}
    {{ assert(graph !~ '(?m)^sofi(_codegen)? .*\b(askama|dioxus|leptos|maud-macro|pretty)\b', 'unexpected Sofi backend, macro or formatter') }}
    {{ assert(graph !~ '(?m)^sofi_(core|types) .*\bcli\b', 'unexpected CLI feature') }}
    {{ assert(graph !~ '(?m)^syn .*\bfull\b', 'unexpected syn/full on the target') }}

_maud-tests graph=(shell(tree + ' -p sofi-tests --features maud --edges normal,dev,build')):
    {{ assert(graph !~ '(?m)^(askama |sofi(_codegen|_compile_tests)? .*\baskama\b)', 'Maud tests pulled in Askama') }}

# check unused dependencies, licenses, bans, and sources
deps:
    cargo bin cargo-machete
    cargo bin cargo-deny --config .config/deny.toml check licenses sources
    just _production-bans

# architecture policy applies to published production graphs, not test consumers
_production-bans:
    cargo bin cargo-deny --exclude-dev --exclude-unpublished --config .config/deny.toml check bans
    cargo bin cargo-deny --manifest-path crates/sofi-core/Cargo.toml --exclude-dev --config .config/deny-core.toml check bans

# release checks
[private]
release-check: doc
    cargo bin cargo-hack check --rust-version --workspace --all-features --locked
    cargo bin cargo-hack check --each-feature --locked
    cargo bin cargo-deny --config .config/deny.toml check advisories licenses sources
    just _production-bans

# preview one crate's version; execute bumps, commits and tags locally after confirmation
[private]
release package level mode="preview":
    {{ assert(package =~ '^[a-zA-Z0-9_-]+$', 'expected one package name') }}
    {{ assert(mode =~ '^(preview|execute)$', 'expected preview or execute') }}
    cargo bin cargo-release {{ if mode == 'execute' { '--execute --no-push --no-publish' } else { 'version' } }} --package={{quote(package)}} -- {{quote(level)}}
