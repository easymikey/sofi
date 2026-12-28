#[cfg(test)]
mod tests {
    //! The same renames through [`sofi::html::Elements`] on the fixture
    //! files.

    use std::error::Error as StdError;

    use rstest::rstest;
    use sofi::{Diagnostic, Error, Errors, html::Elements};
    use sofi_test_common::fixture;

    use crate::support::parsed;

    const BUTTON: &str = "fixtures/button.json";
    const SHOELACE: &str = "fixtures/shoelace-2.20.1.json";

    fn text(elements: &Elements) -> Result<String, Errors> {
        Ok(elements.generate()?.to_string())
    }

    fn failure(elements: &Elements) -> Result<Errors, Box<dyn StdError>> {
        Ok(elements.generate().err().ok_or("generation succeeded")?)
    }

    fn declaration(tag: &str) -> serde_json::Value {
        serde_json::json!({"name": tag, "customElement": true, "tagName": tag})
    }

    #[test]
    fn strip_prefix_shortens_only_available_element_names() {
        let tags = ["ui-button", "ui-string", "ui-self", "ui-x-box", "x-box", "ui-a-b", "ui-a.b"];
        let declarations = tags.map(declaration);
        let manifest =
            serde_json::json!({"modules": [{"path": "ui.js", "declarations": declarations}]});
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom-elements.json");
        fixture::write(&path, manifest.to_string()).unwrap();
        let generated = Elements::new(&path).strip_prefix("ui-").generate().unwrap();
        let code = generated.to_string();
        assert!(code.contains("pub struct Button("));
        assert!(code.contains("<ui-button"));
        assert!(code.contains("pub struct XBox("));
        let conflicts: Vec<_> = generated.diagnostics().map(ToString::to_string).collect();
        assert_eq!(
            conflicts,
            [
                "cannot shorten <ui-string> to \"String\", keeping UiString",
                "cannot shorten <ui-self> to \"Self\", keeping UiSelf",
                "cannot shorten <ui-x-box> to \"XBox\", keeping UiXBox",
                "cannot shorten <ui-a-b> to \"AB\", keeping UiAB",
                "cannot shorten <ui-a.b> to \"AB\", keeping UiAB2",
            ]
        );
    }

    #[test]
    fn rename_emits_the_new_tag_under_the_old_name() {
        let code = text(&Elements::new(BUTTON).rename(parsed(["sl-*=acme-*-v2"]))).unwrap();
        assert!(code.contains("pub struct SlButton"), "{code}");
        assert!(code.contains("<acme-button-v2"), "{code}");
        assert!(!code.contains("<sl-button"), "{code}");
        let plain = text(&Elements::new(BUTTON).rename(parsed(["sl-*=acme-*"]))).unwrap();
        assert!(plain.contains("<acme-button"), "{plain}");
        assert!(!plain.contains("<sl-button"), "{plain}");
    }

    #[test]
    fn only_with_a_question_mark_keeps_the_tag_with_any_one_character() {
        let elements = Elements::new(BUTTON).only(parsed(["sl-?utton"]));
        let code = text(&elements).unwrap();
        assert!(code.contains("pub struct SlButton"), "{code}");
    }

    #[test]
    fn the_first_rule_that_matches_renames_and_other_tags_stay() {
        let elements = Elements::new(SHOELACE)
            .only(parsed(["sl-button", "sl-badge", "sl-icon"]))
            .rename(parsed(["sl-button=acme-btn"]))
            .rename(parsed(["sl-b*=acme-b*"]))
            .rename(parsed(["sl-button=never"]));
        let code = text(&elements).unwrap();
        assert!(code.contains("<acme-btn"), "{code}");
        assert!(code.contains("<acme-badge"), "{code}");
        assert!(code.contains("<sl-icon"), "{code}");
        assert!(!code.contains("never"), "{code}");
    }

    #[test]
    fn only_extends_and_no_globs_change_nothing() {
        let all = Elements::new(SHOELACE);
        let both =
            text(&all.clone().only(parsed(["sl-button"])).only(parsed(["sl-badge"]))).unwrap();
        assert_eq!(both, text(&all.clone().only(parsed(["sl-button", "sl-badge"]))).unwrap());
        assert!(both.contains("SlBadge") && both.contains("SlButton"), "{both}");
        assert!(!both.contains("pub struct SlIcon("), "{both}");
        assert_eq!(text(&all.clone().only([])).unwrap(), text(&all).unwrap());
        let fewer = text(&all.except(parsed(["sl-icon*"])).except(parsed(["sl-button"]))).unwrap();
        assert!(fewer.contains("SlBadge") && !fewer.contains("pub struct SlIcon("), "{fewer}");
        assert!(!fewer.contains("pub struct SlButton "), "{fewer}");
    }

    #[test]
    fn settings_select_by_the_manifest_tag_whatever_the_order() {
        let base = || Elements::new(SHOELACE);
        let a = base()
            .only(parsed(["sl-b*"]))
            .except(parsed(["sl-badge"]))
            .rename(parsed(["sl-*=acme-*"]));
        let b = base()
            .rename(parsed(["sl-*=acme-*"]))
            .except(parsed(["sl-badge"]))
            .only(parsed(["sl-b*"]));
        let code = text(&a).unwrap();
        assert_eq!(code, text(&b).unwrap());
        assert!(code.contains("<acme-button"), "{code}");
        assert!(!code.contains("SlBadge"), "{code}");
    }

    #[rstest]
    #[case::unused(
        Elements::new(BUTTON).only(parsed(["sl-*", "zz-*"])).except(parsed(["md-*"])),
        vec![r#"tag glob "zz-*" matches no tag"#, r#"tag glob "md-*" matches no tag"#]
    )]
    #[case::closest_tag(
        Elements::new(BUTTON).only(parsed(["sl-button", "sl-buton", "zz-*"])),
        vec![
            r#"tag glob "sl-buton" matches no tag; did you mean "sl-button"?"#,
            r#"tag glob "zz-*" matches no tag"#,
        ]
    )]
    fn a_glob_that_matches_no_tag_is_reported(
        #[case] elements: Elements,
        #[case] expected: Vec<&str>,
    ) {
        let generated = elements.generate().unwrap();
        let globs: Vec<_> = generated
            .diagnostics()
            .filter(|diagnostic| matches!(diagnostic, Diagnostic::UnusedGlob { .. }))
            .map(ToString::to_string)
            .collect();
        assert_eq!(globs, expected);
    }

    fn unused(elements: &Elements) -> Result<Vec<Diagnostic>, Errors> {
        Ok(elements
            .generate()?
            .diagnostics()
            .filter(|diagnostic| matches!(diagnostic, Diagnostic::UnusedRename { .. }))
            .cloned()
            .collect())
    }

    #[test]
    fn a_rename_that_only_a_skipped_tag_would_break_is_fine() {
        let elements = Elements::new(SHOELACE)
            .only(parsed(["sl-badge"]))
            .rename(parsed(["sl-icon=icon"]))
            .rename(parsed(["sl-*=acme-*"]));
        let code = text(&elements).unwrap();
        assert!(code.contains("<acme-badge"), "{code}");
        assert_eq!(
            unused(&elements).unwrap(),
            [Diagnostic::UnusedRename { from: "sl-icon".to_owned() }]
        );
    }

    #[test]
    fn a_rename_of_an_emitted_dependency_is_used() {
        let elements = Elements::new(SHOELACE)
            .only(parsed(["sl-dialog"]))
            .rename(parsed(["sl-icon-button=acme-icon-button"]));
        let code = text(&elements).unwrap();
        assert!(code.contains("acme-icon-button"), "{code}");
        assert_eq!(unused(&elements).unwrap(), Vec::<Diagnostic>::new());
    }

    #[test]
    fn an_emitted_dependency_cannot_be_renamed_to_its_parent() {
        let errors = failure(
            &Elements::new(SHOELACE)
                .only(parsed(["sl-dialog"]))
                .rename(parsed(["sl-icon-button=sl-dialog"])),
        )
        .unwrap();
        assert!(errors.into_iter().any(|error| matches!(error, Error::RenameCollision { .. })));
    }

    #[test]
    fn a_collision_reports_the_rule_that_renamed_the_first_tag() {
        let elements = Elements::new("fixtures/dependent.json")
            .rename(parsed(["*-a=*-shared", "x-b=x-shared"]));
        let errors: Vec<_> = failure(&elements).unwrap().into_iter().collect();
        assert!(
            matches!(errors.as_slice(), [Error::RenameCollision { first, second, renamed, from, to }]
                if first.as_str() == "x-a"
                    && second.as_str() == "x-b"
                    && renamed.as_str() == "x-shared"
                    && from == "*-a"
                    && to == "*-shared"),
            "{errors:?}"
        );
    }

    #[test]
    fn a_rename_of_an_emitted_dependency_is_still_validated() {
        let errors = failure(
            &Elements::new(SHOELACE)
                .only(parsed(["sl-dialog"]))
                .rename(parsed(["sl-icon-button=button"])),
        )
        .unwrap();
        let shown = errors.to_string();
        let kinds: Vec<_> = errors.into_iter().collect();
        assert!(matches!(kinds.as_slice(), [Error::RenamedTag { .. }]), "{kinds:?}");
        assert!(shown.contains("gives \"button\""), "{shown}");
    }

    #[test]
    fn a_rule_that_renames_nothing_is_a_diagnostic() {
        let generated = Elements::new(BUTTON)
            .rename(parsed(["md-*=x-*"]))
            .rename(parsed(["sl-*=acme-*"]))
            .rename(parsed(["sl-button=never-used"]))
            .generate()
            .unwrap();
        let unused: Vec<_> = generated
            .diagnostics()
            .filter(|diagnostic| matches!(diagnostic, Diagnostic::UnusedRename { .. }))
            .collect();
        let expected =
            ["md-*", "sl-button"].map(|from| Diagnostic::UnusedRename { from: from.to_owned() });
        assert_eq!(unused, expected.iter().collect::<Vec<_>>());
    }
}
