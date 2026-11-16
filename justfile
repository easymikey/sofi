# list recipes
default:
    @just --list

# every check of the commit and push stages
gate: fmt-check spell lint style test doc regen-check deps audit unused-deps msrv

# install git hooks and pinned tools, once after clone
setup:
    prek install --hook-type pre-commit --hook-type commit-msg --hook-type pre-push
    test -f Cargo.lock || cargo generate-lockfile
    cargo bin --install

# commit stage

# format the code
fmt:
    cargo fmt --all

# check formatting
fmt-check:
    cargo fmt --all --check

# check spelling
spell:
    cargo bin typos

# push stage

# run clippy with every feature; generated-dioxus and generated-leptos build dioxus and leptos, `check-dioxus` and `check-leptos` run them
lint:
    cargo clippy --workspace --exclude generated-dioxus --exclude generated-leptos --all-targets --all-features --locked -- -D warnings
    cargo clippy -p generated-dioxus -p generated-leptos --lib --all-features --locked -- -D warnings

# run the tests of the crates `check-dioxus` and `check-leptos` do not cover
test:
    cargo bin cargo-nextest run --workspace --exclude generated-dioxus --exclude generated-leptos --all-features --locked

# run the doctests and build the docs with rustdoc lints as errors; the generated-* crates only compile checked-in files, upstream docs included
doc:
    cargo test --doc --workspace --exclude generated-core --exclude generated-maud --exclude generated-dioxus --exclude generated-leptos --all-features --locked
    RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --workspace --exclude sofi-cli --exclude generated-core --exclude generated-maud --exclude generated-dioxus --exclude generated-leptos --all-features --locked

# check what clippy cannot (scripts/style.sh)
style:
    sh scripts/style.sh

# fail when a checked-in generated file differs from what the CLI emits
regen-check:
    sh scripts/regen.sh
    git diff --exit-code -- 'crates/*/tests/generated/*'

# licenses, bans, sources; runs when Cargo files change
deps:
    cargo bin cargo-deny check licenses bans sources

# find unused dependencies
unused-deps:
    cargo bin cargo-machete

# lint and test generated-dioxus, which compiles the checked-in dioxus-backend files; slow, so not in `gate`
check-dioxus:
    cargo clippy -p generated-dioxus --all-targets --all-features --locked -- -D warnings
    cargo bin cargo-nextest run -p generated-dioxus --all-features --locked

# lint and test generated-leptos, which compiles the checked-in leptos-backend files; slow, so not in `gate`
check-leptos:
    cargo clippy -p generated-leptos --all-targets --all-features --locked -- -D warnings
    cargo bin cargo-nextest run -p generated-leptos --all-features --locked

# run sofi against a private Verdaccio in Docker; slow, so not in `gate`
e2e-registry:
    sh scripts/e2e-registry.sh

# weekly

# check advisories
audit:
    cargo bin cargo-deny check advisories

# build with the MSRV from Cargo.toml
msrv:
    #!/usr/bin/env bash
    set -euo pipefail
    version="$(cargo metadata --no-deps --format-version 1 | jq -r '.packages[0].rust_version')"
    rustup toolchain install "$version" --profile minimal
    cargo "+$version" check -p sofi --features maud,leptos,dioxus --locked
    cargo "+$version" check -p sofi-cli --locked

# release

# release checks
release-check: msrv doc
    cargo bin cargo-hack check --each-feature --no-dev-deps
    cargo bin cargo-deny check

# bump, commit and tag locally; asks [y/N]
release level:
    cargo bin cargo-release {{level}} --workspace --execute --no-push --no-publish

# publish every crate; only after an explicit yes
publish:
    cargo publish --workspace

# push main, then the tag alone; after an explicit yes
push-release:
    git push origin main
    for tag in $(git tag --points-at HEAD); do git push origin "refs/tags/$tag"; done

# changelog section of a tag
release-notes tag:
    #!/usr/bin/env bash
    set -euo pipefail
    tag="{{ tag }}"
    version="${tag#v}"
    if [ "$version" = "$tag" ] || [ -z "$version" ]; then
        echo "release-notes: '$tag' is not v<version>" >&2
        exit 1
    fi
    notes="$(awk -v head="## $version (" '
        /^## / { if (found) exit; found = index($0, head) == 1; next }
        found { print }
    ' CHANGELOG.md)"
    if [ -z "$(printf '%s' "$notes" | tr -d '[:space:]')" ]; then
        echo "release-notes: no notes for $version in CHANGELOG.md" >&2
        exit 1
    fi
    printf '%s\n' "$notes" | awk 'NF { started = 1 } started'

# regenerate every checked-in generated file
regen:
    sh scripts/regen.sh

# serve every ui-kit component rendered by the generated maud code; prints the URL
demo:
    cargo run -q -p sofi-cli -- fetch --manifest fixtures/ui-kit/dist/custom-elements.json
    cargo run -q -p sofi-cli -- vendor examples/browser-demo/static/vendor --manifest fixtures/ui-kit/dist/custom-elements.json
    cargo run -q --manifest-path examples/browser-demo/Cargo.toml
