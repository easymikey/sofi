#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi::{Diagnostic, Input, Member, html::Elements};
    use sofi_test_common::fixture;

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
    fn a_missing_export_watches_the_mapped_declaration() {
        let generated = Elements::new("fixtures/exports/missing.json").generate().unwrap();
        let root = fixture::canonicalize("fixtures/exports").unwrap();
        assert!(generated.inputs.contains(&Input::Absent { path: root.join("types/absent.d.ts") }));
    }

    #[rstest]
    #[case::jsx("./view.jsx", "{}")]
    #[case::tsx("./view.tsx", "{}")]
    #[case::internal_import("#view", r##"{"imports":{"#view":"./view.js"}}"##)]
    #[case::package_root(
        "view-kit",
        r#"{"name":"view-kit","exports":{".":{"types":"./view.d.ts"}}}"#
    )]
    #[case::preferred_over_legacy_types(
        "view-kit",
        r#"{"name":"view-kit","types":"legacy.d.ts","exports":{".":{"types":"./view.d.ts"}}}"#
    )]
    fn declarations_are_watched_then_resolved_without_ambient_packages(
        #[case] specifier: &str,
        #[case] package: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = fixture::canonicalize(tmp.path()).unwrap();
        let manifest = root.join("custom-elements.json");
        fixture::copy("fixtures/exports/missing.json", &manifest).unwrap();
        fixture::write(root.join("package.json"), package).unwrap();
        fixture::write(
            root.join("missing.d.ts"),
            format!("export * from '{specifier}'; export * from 'ambient';"),
        )
        .unwrap();
        let ambient = root.join("node_modules/ambient");
        fixture::create_dir(&ambient).unwrap();
        let declaration = "export type Gone = 'a' | 'b';";
        fixture::write(ambient.join("index.d.ts"), declaration).unwrap();
        let path = root.join("view.d.ts");
        let missing = Elements::new(&manifest).generate().unwrap();
        assert!(matches!(missing.diagnostics().next(), Some(Diagnostic::Unresolved { .. })));
        assert!(missing.inputs.contains(&Input::Absent { path: path.clone() }));

        fixture::write(&path, declaration).unwrap();
        let generated = Elements::new(&manifest).generate().unwrap();
        assert_eq!(generated.diagnostics().next(), None);
        assert!(generated.inputs.contains(&Input::Project { path }));
    }

    #[cfg(unix)]
    #[rstest]
    #[case::relative("../view.jsx")]
    #[case::symlink("./link/view.tsx")]
    #[case::dangling_symlink("./dangling/view.tsx")]
    #[case::mapped("#view")]
    fn missing_declarations_outside_the_package_are_not_watched(#[case] specifier: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("pkg");
        fixture::create_dir(&root).unwrap();
        fixture::symlink(tmp.path(), root.join("link")).unwrap();
        fixture::symlink(tmp.path().join("absent"), root.join("dangling")).unwrap();
        let manifest = root.join("custom-elements.json");
        fixture::copy("fixtures/exports/missing.json", &manifest).unwrap();
        fixture::write(root.join("package.json"), r##"{"imports":{"#view":"./link/view.js"}}"##)
            .unwrap();
        fixture::write(root.join("missing.d.ts"), format!("export * from '{specifier}';")).unwrap();
        let generated = Elements::new(manifest).generate().unwrap();
        assert!(
            !generated.inputs.iter().any(
                |input| matches!(input, Input::Absent { path } if path.ends_with("view.d.ts"))
            )
        );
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
