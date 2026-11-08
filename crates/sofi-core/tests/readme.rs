#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! The Rust examples of `readme.md` compile: each fenced `rust` block appears
//! verbatim in a compiled file.

#[path = "readme/core.rs"] pub mod core_example;

const README: &str = include_str!("../../../readme.md");

/// Files the README examples are compiled in: here, and in the maud, leptos and
/// Dioxus crates.
const SOURCES: [&str; 4] = [
    include_str!("readme/core.rs"),
    include_str!("../../sofi-maud/tests/readme/maud.rs"),
    include_str!("../../sofi-leptos/tests/compile/readme.rs"),
    include_str!("../../sofi-dioxus/tests/compile/readme.rs"),
];

#[test]
fn every_rust_block_is_compiled() {
    let blocks: Vec<&str> = README
        .split("```rust\n")
        .skip(1)
        .filter_map(|rest| rest.split("```").next())
        .collect();
    assert_eq!(blocks.len(), SOURCES.len());
    let missing: Vec<&str> = blocks
        .into_iter()
        .filter(|block| !SOURCES.iter().any(|source| source.contains(block)))
        .collect();
    assert_eq!(missing, Vec::<&str>::new(), "not compiled anywhere");
}
