# 0004: One crate `sofi` is the binary and the build.rs library

- Status: accepted
- Date: 2026-11-12

## Context

Users meet sofi in two ways: `cargo install sofi` for the command, and a `[build-dependencies]` line for `build.rs`. Until now the command lived in `sofi-cli` and a build script named a port crate directly (`sofi_maud::build`). Nothing had been published yet, so the crate layout could still change without a deprecation release.

## Options

- Keep `sofi-cli` and let build scripts depend on the port crates: two names to learn, and `cargo install sofi` installs nothing.
- One crate `sofi` with the binary behind a `cli` feature that is off by default: `cargo install sofi` fails until the user adds `--features cli`.
- One crate `sofi` with `cli` on by default and the ports as features: a build.rs user writes `default-features = false`.

## Decision

`crates/sofi` is the facade: library modules `sofi::html` (always present), `sofi::maud`, `sofi::leptos`, `sofi::dioxus` behind features of the same name, and the `sofi` binary behind `cli`. `cli` is the default and enables every port, because `sofi gen --backend X` dispatches over all of them. There is no `html` feature: the html port is `sofi-core` itself, which the facade always needs. `sofi-core` and the three port crates stay published as internals; a custom backend implements `sofi_core::Backend` and depends on `sofi-core` directly.

`cli` wins the default because the install command is the first thing a user types and must work bare. A build.rs user copies one snippet that already says `default-features = false`; forgetting it costs compile time (`clap`, `toml` and the other ports in the build graph) and never wrong output.

## Consequences

Five crates version together: the facade pins exact port versions through `workspace.dependencies`, so release is one shared version and one tag. A user who names `sofi` and `sofi-maud` at different versions gets two `Plan` types that do not unify. A missing port feature surfaces as `E0433` with rustc's "configured out" note. Each internal crate's root doc points at `sofi`, since search can land a user on its docs.rs page.
