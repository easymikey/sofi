//! A specifier naming the library itself resolves through the `exports` of its
//! package.json; any other bare specifier leads nowhere.

#[cfg(test)]
mod tests {
    use sofi::{Diagnostic, html::Elements};

    /// The diagnostics of generating from `exports/{manifest}`.
    fn diagnostics(manifest: &str) -> Vec<Diagnostic> {
        Elements::new(format!("tests/fixtures/exports/{manifest}"))
            .generate()
            .unwrap()
            .diagnostics()
            .cloned()
            .collect()
    }

    #[test]
    fn a_subpath_pattern_and_nested_conditions_resolve_own_library_types() {
        // given `Mode` behind the pattern `./*.js` with nested `import` and `types`
        // conditions, and `Size` behind the subpath `./sizes` with a list of
        // targets when the manifest is generated
        let found = diagnostics("custom-elements.json");
        // then both types are found
        assert_eq!(found, []);
    }

    #[test]
    fn a_subpath_that_exports_does_not_lead_to_is_unresolved() {
        // given an import of `exports-kit/absent.js`, whose file does not exist
        // when the manifest is generated
        let found = diagnostics("missing.json");
        // then the type stays unresolved
        assert_eq!(
            found,
            [Diagnostic::Unresolved {
                tag: "x-a".parse().unwrap(),
                names: vec!["gone".to_owned()]
            }]
        );
    }
}
