[private]
default:
    @just --list --unsorted

# keeps each manifest's table order and blank-line groups as written
sort_flags := "--workspace --grouped --no-format --order package,bin,test,features,package.metadata.docs.rs,dependencies,dev-dependencies,build-dependencies,package.metadata.cargo-machete,lints"

# install git hooks and pinned tools, once after clone
setup:
    cargo bin --install
    cargo bin prek install --hook-type pre-commit --hook-type commit-msg --hook-type pre-push

# run all local checks required before a pull request
check: fmt-check spell lint features test-all doc deps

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

# check each feature combination in isolation
features:
    cargo bin cargo-hack check --each-feature --workspace --exclude sofi-compile-tests --locked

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
    SOFI_BLESS=1 cargo test --locked -q -p sofi-cli --test it cli_docs::tests::the_cli_reference

# check unused dependencies, licenses, bans, and sources
deps:
    cargo bin cargo-machete
    cargo bin cargo-deny --config .config/deny.toml check licenses sources
    cargo bin cargo-deny --exclude-dev --exclude-unpublished --config .config/deny.toml check bans
    cargo bin cargo-deny --manifest-path crates/sofi-core/Cargo.toml --exclude-dev --config .config/deny-core.toml check bans

# release checks
[private]
release-check: doc
    cargo bin cargo-hack check --rust-version --workspace --all-features --locked
    cargo bin cargo-hack check --each-feature --locked
    cargo bin cargo-deny --config .config/deny.toml check advisories licenses sources
    cargo bin cargo-deny --exclude-dev --exclude-unpublished --config .config/deny.toml check bans
    cargo bin cargo-deny --manifest-path crates/sofi-core/Cargo.toml --exclude-dev --config .config/deny-core.toml check bans

# preview one crate's version; execute bumps, commits and tags locally after confirmation
[private]
release package level mode="preview":
    {{ assert(package =~ '^[a-zA-Z0-9_-]+$', 'expected one package name') }}
    {{ assert(mode =~ '^(preview|execute)$', 'expected preview or execute') }}
    cargo bin cargo-release {{ if mode == 'execute' { '--execute --no-push --no-publish' } else { 'version' } }} --package={{quote(package)}} -- {{quote(level)}}

bench_home := env('XDG_CACHE_HOME', home_directory() / '.cache') / 'sofi-benchmarks'
bench_target := env('CARGO_TARGET_DIR', bench_home / 'target')
criterion_home := env('CRITERION_HOME', bench_home / 'criterion')
bench_cmd := 'CRITERION_HOME=' + quote(criterion_home) + ' cargo bench --locked --manifest-path benchmarks/Cargo.toml --target-dir ' + quote(bench_target)

# time both suites without allocation tracking
bench:
    {{bench_cmd}}

# count allocations separately with Divan
bench-memory:
    {{bench_cmd}} --bench mentions --features allocations

# save the generation reference before changing the code
bench-baseline:
    {{bench_cmd}} --bench generation -- --save-baseline before

# compare generation without replacing the reference
bench-compare:
    {{bench_cmd}} --bench generation -- --baseline before
