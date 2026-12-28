# Sofi

Type-safe Rust UI library turning Web Component manifests (`custom-elements.json`, `.d.ts`, `package.json`) into typed bindings for Maud, Leptos, Dioxus, and HTML, plus self-contained browser bundles. See [ARCHITECTURE.md](ARCHITECTURE.md).

## Skills

- [.agents/skills/sofi-setup/SKILL.md](.agents/skills/sofi-setup/SKILL.md): `Cargo.toml` (`[package.metadata.sofi]`) + `sofi.lock`, registry auth (`SOFI_REGISTRY_TOKEN` / `SOFI_REGISTRY_AUTH`), `build.rs` bundling, and workspace UI crates.
- [.agents/skills/sofi-maud/SKILL.md](.agents/skills/sofi-maud/SKILL.md): `sofi::ui!(htmx)` / `sofi::ui!(pub htmx)`, typed `html!`, `kit-*` / `*-kit-*` / `*-ui-*` components, `#[derive(Props)]`, CSS tokens, and strict `hx-*` checks.

## Non-obvious invariants

- Keep workspace sources free of `#[allow]`, `#[expect]`, `super::`, and `crate::*::*` glob imports.
- `sofi-types` is `#![no_std]` + `alloc`; `sofi-core` and `sofi-codegen` perform zero filesystem, env, clock, or network I/O; `sofi/src/files/{bounded,output,stage,watch}.rs` owns checked file staging and snapshots, and `sofi/src/{build_host,cli_build}.rs` owns process-host access (enforced by AST checks in `tests/architecture.rs`).
- All documentation (`README.md`, `docs/`, `CONTRIBUTING.md`, `GLOSSARY.md`, `CHANGELOG.md`, `ARCHITECTURE.md`) and diagnostics are written in English.

## Verification

- `just check` (or `just fmt-check && just spell && just lint && just test` while iterating)
- After editing `README.md` (`<!-- starter-example -->`) or `crates/sofi-cli/starter/`: `just test-consumer`
- After editing `clap` flags or `SOFIxxxx` diagnostics: `just cli-docs`
