nightly := "nightly-2026-10-30"

default: gate

gate: fmt-check spell clippy test

fmt:
    cargo +{{ nightly }} fmt --all

fmt-check:
    cargo +{{ nightly }} fmt --all --check

spell:
    cargo bin typos

clippy:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

test:
    cargo bin cargo-nextest run --workspace --all-features --locked

hooks:
    git config core.hooksPath .githooks
