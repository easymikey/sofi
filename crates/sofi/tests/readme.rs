//! The Rust examples of `readme.md` compile: each fenced `rust` block appears
//! verbatim in a compiled file.

#[rustfmt::skip]
#[path = "readme/core.rs"]
mod core_example;

const README: &str = include_str!("../../../readme.md");

/// Files the README examples are compiled in: here, in the maud tests and in
/// `sofi-compile-tests` for leptos and Dioxus.
const SOURCES: [&str; 4] = [
    include_str!("readme/core.rs"),
    include_str!("maud/readme/maud.rs"),
    include_str!("../../../tests/compile/src/for_leptos/readme.rs"),
    include_str!("../../../tests/compile/src/for_dioxus/readme.rs"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rust_block_is_compiled() {
        let blocks: Vec<&str> =
            README.split("```rust\n").skip(1).filter_map(|rest| rest.split("```").next()).collect();
        assert_eq!(blocks.len(), SOURCES.len());
        let missing: Vec<&str> = blocks
            .into_iter()
            .filter(|block| !SOURCES.iter().any(|source| source.contains(block)))
            .collect();
        assert_eq!(missing, Vec::<&str>::new(), "not compiled anywhere");
    }
}
