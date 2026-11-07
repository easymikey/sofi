#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! The Rust examples of `readme.md` compile: each fenced `rust` block appears
//! verbatim in a compiled file.

#[path = "readme/core.rs"] pub mod core_example;
#[path = "readme/maud.rs"] pub mod maud_example;

const README: &str = include_str!("../../../readme.md");

/// Files the README examples are compiled in: here, and in the leptos and
/// Dioxus check crates.
const SOURCES: [&str; 4] = [
    include_str!("readme/core.rs"),
    include_str!("readme/maud.rs"),
    include_str!("../../sofi-leptos-check/src/readme.rs"),
    include_str!("../../sofi-dioxus-check/src/readme.rs"),
];

#[test]
fn every_rust_block_is_compiled() {
    let blocks: Vec<&str> = README
        .split("```rust\n")
        .skip(1)
        .filter_map(|rest| rest.split("```").next())
        .collect();
    assert_eq!(blocks.len(), SOURCES.len());
    for block in blocks {
        assert!(
            SOURCES.iter().any(|source| source.contains(block)),
            "not compiled anywhere:\n{block}"
        );
    }
}
