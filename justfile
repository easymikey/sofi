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

# commit stage

# format the code
fmt:
    cargo fmt

# check formatting
fmt-check:
    cargo fmt --check

# check spelling
spell:
    cargo bin typos

# push stage

# run clippy with every feature; `sofi-compile-tests` generates and compiles the code of every backend, so it has its own line
lint:
    cargo clippy --workspace --exclude sofi-compile-tests --all-targets --all-features --locked -- -D warnings
    cargo clippy -p sofi-compile-tests --all-targets --all-features --locked -- -D warnings

# run the tests and doctests of the crates `check-dioxus` and `check-leptos` do not cover
test:
    cargo bin cargo-nextest run --workspace --exclude sofi-compile-tests --all-features --locked --no-tests=warn
    cargo test --doc --workspace --exclude sofi-compile-tests --all-features --locked

# build the docs with rustdoc lints as errors; sofi-compile-tests only compiles generated code, upstream docs included
doc:
    RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --workspace --exclude sofi-cli --exclude sofi-compile-tests --all-features --locked

# check what clippy cannot (scripts/style.sh)
style:
    sh scripts/style.sh

# licenses, bans, sources; runs when Cargo files change
deps:
    cargo bin cargo-deny check licenses bans sources

# find unused dependencies
unused-deps:
    cargo bin cargo-machete

# lint and test the code generated for dioxus, compiled against dioxus; slow, so not in `gate`
check-dioxus:
    cargo clippy -p sofi-compile-tests --features dioxus --all-targets --locked -- -D warnings
    cargo bin cargo-nextest run -p sofi-compile-tests --features dioxus --locked

# lint and test the code generated for leptos, compiled against leptos; slow, so not in `gate`
check-leptos:
    cargo clippy -p sofi-compile-tests --features leptos --all-targets --locked -- -D warnings
    cargo bin cargo-nextest run -p sofi-compile-tests --features leptos --locked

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
    stable_version="$(rustup run stable rustc --version | awk '{print $2}')"
    cargo metadata --no-deps --format-version 1 | jq -r '.workspace_members as $members | .packages[] | select(.id as $id | $members | index($id)) | select(.rust_version != null) | [.name, .rust_version] | @tsv' | while IFS=$'\t' read -r package version; do
        case "$stable_version" in
            "$version"|"$version".*) toolchain=stable ;;
            *) toolchain="$version"; rustup toolchain install "$toolchain" --profile minimal ;;
        esac
        cargo "+$toolchain" check -p "$package" --locked --all-features
    done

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

# serve every ui-kit component rendered by the generated maud code; prints the URL
demo:
    cargo run -q -p sofi-cli -- fetch --manifest fixtures/ui-kit/dist/custom-elements.json
    cargo run -q -p sofi-cli -- vendor examples/browser-demo/static/vendor --manifest fixtures/ui-kit/dist/custom-elements.json
    cargo run -q --manifest-path examples/browser-demo/Cargo.toml
