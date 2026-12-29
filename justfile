[private]
default:
    @just --list --unsorted

# keeps each manifest's table order and blank-line groups as written
sort_flags := "--workspace --grouped --no-format --order package,bin,test,features,package.metadata.docs.rs,dependencies,dev-dependencies,build-dependencies,package.metadata.cargo-machete,lints"
hack_packages := "--workspace --exclude sofi-tests"

# install git hooks and pinned tools, once after clone
setup:
    cargo bin --install
    cargo bin prek install --hook-type pre-commit --hook-type commit-msg --hook-type pre-push

# run all local checks required before a pull request
check: fmt-check spell lint features test-all doc deps

# format the code and manifests
fmt:
    cargo fmt
    cargo bin cargo-sort {{ sort_flags }}

# run clippy across the workspace
lint:
    cargo clippy --workspace --exclude sofi-compile-tests --all-targets --all-features --locked -- -D warnings
    cargo clippy -p sofi-compile-tests --all-targets --all-features --locked -- -D warnings

# run fast unit and integration tests (optional filter, e.g. `just test registry` or `just test -p sofi-core`)
test *filter:
    cargo bin cargo-nextest run --workspace --exclude sofi-compile-tests --all-features --locked --no-tests=warn -E 'not binary(compile_fail)' {{ filter }}

# build the docs, rustdoc warnings are errors
doc:
    RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --workspace --exclude sofi-cli --exclude sofi-compile-tests --all-features --locked

# regenerate docs/reference/cli.md from the clap definitions
cli-docs:
    SOFI_BLESS=1 cargo test --locked -q -p sofi-cli --test it cli_docs::tests::the_cli_reference

bench_home := env('XDG_CACHE_HOME', home_directory() / '.cache') / 'sofi-benchmarks'
bench_target := env('CARGO_TARGET_DIR', bench_home / 'target')
criterion_home := env('CRITERION_HOME', bench_home / 'criterion')
bench_cmd := 'CRITERION_HOME=' + quote(criterion_home) + ' cargo bench --locked --manifest-path benchmarks/Cargo.toml --target-dir ' + quote(bench_target)

# run microbenchmarks: `just bench` (run|memory|baseline|compare)
bench mode="run":
    {{ assert(mode =~ '^(run|memory|baseline|compare)$', 'expected run, memory, baseline, or compare') }}
    {{ if mode == 'memory' { bench_cmd + ' --bench mentions --features allocations' } else if mode == 'baseline' { bench_cmd + ' --bench generation -- --save-baseline before' } else if mode == 'compare' { bench_cmd + ' --bench generation -- --baseline before' } else { bench_cmd } }}

[private]
fmt-check:
    cargo fmt --check
    cargo bin cargo-sort {{ sort_flags }} --check

[private]
spell:
    cargo bin typos --config .config/typos.toml

[private]
features:
    cargo bin cargo-hack check --each-feature {{ hack_packages }} --exclude sofi-compile-tests --locked

[private]
test-all: test-workspace test-compile

[private]
test-workspace: test-consumer
    CARGO_ALIAS_NEXTEST="bin cargo-nextest" cargo bin cargo-insta test --workspace --exclude sofi-compile-tests --all-features --test-runner nextest --dnd --unreferenced=reject --check
    cargo test --doc --workspace --exclude sofi-compile-tests --all-features --locked

[private]
test-compile:
    cargo bin cargo-nextest run -p sofi-compile-tests --lib --all-features --locked
    cargo bin cargo-nextest run -p sofi-compile-tests --no-default-features --features maud --test compile_fail --locked

[private]
test-consumer:
    cargo fetch --locked
    cargo fetch --locked --manifest-path examples/cli-build/Cargo.toml
    cargo fetch --locked --manifest-path examples/maud-028/Cargo.toml
    cargo bin cargo-nextest run -p sofi-cli --test consumer --locked --run-ignored only

[private]
deps:
    cargo bin cargo-machete
    cargo bin cargo-deny --config .config/deny.toml check licenses sources
    cargo bin cargo-deny --exclude-dev --exclude-unpublished --config .config/deny.toml check bans

[private]
release-check: doc deps
    cargo bin cargo-hack check --rust-version {{ hack_packages }} --all-features --locked
    cargo bin cargo-hack check --each-feature {{ hack_packages }} --locked
    cargo bin cargo-deny --config .config/deny.toml check advisories

[private]
release package level mode="preview":
    {{ assert(package =~ '^[a-zA-Z0-9_-]+$', 'expected one package name') }}
    {{ assert(mode =~ '^(preview|execute)$', 'expected preview or execute') }}
    cargo bin cargo-release {{ if mode == 'execute' { '--execute --no-push --no-publish' } else { 'version' } }} --package={{quote(package)}} -- {{quote(level)}}
