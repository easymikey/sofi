# 0002: The core does no IO, enforced by clippy

- Status: accepted
- Date: 2026-11-08

## Context

sofi is a functional core with an imperative shell: manifests, package files and generated files are read and written only in `sofi-core/src/disk.rs`, `inputs.rs` and `resolution.rs`, the cargo environment is read only in `sofi-core/src/cargo.rs`, and the CLI owns the terminal. Until now only review kept it that way; a stray `std::fs::read_to_string` in the core would have compiled.

## Options

- Review only: free, and it already slipped elsewhere.
- Split the crates so the pure crate has no IO dependencies: the compiler enforces it, but it is a larger change (planned as D7).
- `disallowed-methods` in a per-crate `clippy.toml`: a few lines now, enforced by the gate.

## Decision

Each library crate (`sofi-core`, `sofi-maud`, `sofi-leptos`, `sofi-dioxus`) has a `clippy.toml` that bans filesystem, environment, process and sleep calls. `disk.rs`, `inputs.rs`, `resolution.rs` and `cargo.rs` carry `#![expect(clippy::disallowed_methods, reason = "the imperative shell")]`; tests that set up files carry the same expect with their own reason. Lint levels stay in the workspace `Cargo.toml`; `clippy.toml` holds only the lists. clippy reads the nearest file only, so the four files repeat one list.

## Consequences

New IO in the core fails `just clippy`, and the exemption is visible in the file that takes it. cargo does not rebuild when `clippy.toml` changes: after editing it, touch the crate's sources or `cargo clean -p` to see the new result. The D7 crate split may later replace these lists with dependency boundaries.
