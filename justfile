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

# Compiles the checked-in Dioxus-backend files; slow, so not in `gate`.
check-dioxus:
    cargo check --manifest-path crates/sofi-dioxus-check/Cargo.toml --locked

hooks:
    git config core.hooksPath .githooks

# Compiles the checked-in leptos-backend files; slow, so not in `gate`.
check-leptos:
    cargo clippy --manifest-path crates/sofi-leptos-check/Cargo.toml --locked -- -D warnings
# Regenerates every checked-in generated file.
regen:
    sh scripts/regen.sh
