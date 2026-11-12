nightly := "nightly-2026-10-30"

default: gate

gate: fmt-check spell deny clippy style test doc regen-check msrv

fmt:
    cargo +{{ nightly }} fmt --all

fmt-check:
    cargo +{{ nightly }} fmt --all --check

deny:
    cargo bin cargo-deny check

spell:
    cargo bin typos

# sofi-dioxus and sofi-leptos test targets build dioxus and leptos;
# `check-dioxus` and `check-leptos` run them.
clippy:
    cargo clippy --workspace --exclude sofi-dioxus --exclude sofi-leptos --all-targets --all-features --locked -- -D warnings
    cargo clippy -p sofi-dioxus -p sofi-leptos --lib --all-features --locked -- -D warnings

test:
    cargo bin cargo-nextest run --workspace --exclude sofi-dioxus --exclude sofi-leptos --all-features --locked

# Doctests of the crates `test` covers.
doc:
    cargo test --doc --workspace --exclude sofi-dioxus --exclude sofi-leptos --all-features --locked
    RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --workspace --exclude sofi-dioxus --exclude sofi-leptos --all-features --locked

# Fails when a checked-in generated file differs from what the CLI emits.
regen-check:
    sh scripts/regen.sh
    git diff --exit-code -- 'crates/*/tests/generated/*'

# Lints and tests sofi-dioxus with its test targets, which compile the
# checked-in dioxus-backend files; slow, so not in `gate`.
check-dioxus:
    cargo clippy -p sofi-dioxus --all-targets --all-features --locked -- -D warnings
    cargo bin cargo-nextest run -p sofi-dioxus --all-features --locked
    cargo test --doc -p sofi-dioxus --all-features --locked

# Checks the declared `rust-version`.
msrv:
    cargo +1.88 check -p sofi --no-default-features --features maud,leptos,dioxus --locked
    cargo +1.88 check -p sofi --locked

hooks:
    git config core.hooksPath .githooks

# Lints and tests sofi-leptos with its test targets, which compile the
# checked-in leptos-backend files; slow, so not in `gate`.
check-leptos:
    cargo clippy -p sofi-leptos --all-targets --all-features --locked -- -D warnings
    cargo bin cargo-nextest run -p sofi-leptos --all-features --locked
    cargo test --doc -p sofi-leptos --all-features --locked

# Regenerates every checked-in generated file.
regen:
    sh scripts/regen.sh

style:
    sh scripts/style.sh

# Serves every ui-kit component rendered by the generated maud code; prints the URL.
demo:
    cargo run -q -p sofi -- fetch --manifest fixtures/ui-kit/dist/custom-elements.json
    cargo run -q -p sofi -- assets examples/browser-demo/static/vendor --manifest fixtures/ui-kit/dist/custom-elements.json
    cargo run -q --manifest-path examples/browser-demo/Cargo.toml
