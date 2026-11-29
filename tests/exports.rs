#[cfg(test)]
mod tests {
    use sofi::{Diagnostic, Member, html::Elements};

    /// The diagnostics of generating from `exports/{manifest}`.
    fn manifest_diagnostics(manifest: &str) -> Vec<Diagnostic> {
        Elements::new(format!("fixtures/exports/{manifest}"))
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
        let diagnostics = manifest_diagnostics("custom-elements.json");
        // then both types are found
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn a_subpath_that_exports_does_not_lead_to_is_unresolved() {
        // given an import of `exports-kit/absent.js`, whose file does not exist
        // when the manifest is generated
        let diagnostics = manifest_diagnostics("missing.json");
        // then the type stays unresolved
        assert_eq!(
            diagnostics,
            [Diagnostic::Unresolved {
                tag: "x-a".parse().unwrap(),
                member: Member::Attribute,
                name: "gone".to_owned(),
                ty: "Gone".to_owned(),
            }]
        );
    }
}
