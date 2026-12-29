#[cfg(test)]
mod tests {
    //! Manifest tag filters and Rust builder name shortening.

    use rstest::rstest;
    use sofi::{Diagnostic, Errors, maud::Elements};
    use sofi_test_common::fixture;

    use crate::support::parsed;

    const BUTTON: &str = "fixtures/button.json";
    const SHOELACE: &str = "fixtures/shoelace-2.20.1.json";

    fn text(elements: &Elements) -> Result<String, Errors> {
        Ok(elements.generate()?.to_string())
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
        assert!(code.contains("pub struct Button "));
        assert!(code.contains("<ui-button"));
        assert!(code.contains("pub struct XBox "));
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
    fn only_with_a_question_mark_keeps_the_tag_with_any_one_character() {
        let elements = Elements::new(BUTTON).only(parsed(["sl-?utton"]));
        let code = text(&elements).unwrap();
        assert!(code.contains("pub struct SlButton"), "{code}");
    }

    #[test]
    fn only_extends_and_no_globs_change_nothing() {
        let all = Elements::new(SHOELACE);
        let both =
            text(&all.clone().only(parsed(["sl-button"])).only(parsed(["sl-badge"]))).unwrap();
        assert_eq!(both, text(&all.clone().only(parsed(["sl-button", "sl-badge"]))).unwrap());
        assert!(both.contains("SlBadge") && both.contains("SlButton"), "{both}");
        assert!(!both.contains("pub struct SlIcon "), "{both}");
        assert_eq!(text(&all.clone().only([])).unwrap(), text(&all).unwrap());
        let fewer = text(&all.except(parsed(["sl-icon*"])).except(parsed(["sl-button"]))).unwrap();
        assert!(fewer.contains("SlBadge") && !fewer.contains("pub struct SlIcon "), "{fewer}");
        assert!(!fewer.contains("pub struct SlButton "), "{fewer}");
    }

    #[test]
    fn settings_select_by_the_manifest_tag_whatever_the_order() {
        let base = || Elements::new(SHOELACE);
        let a = base().only(parsed(["sl-b*"])).except(parsed(["sl-badge"])).strip_prefix("sl-");
        let b = base().strip_prefix("sl-").except(parsed(["sl-badge"])).only(parsed(["sl-b*"]));
        let code = text(&a).unwrap();
        assert_eq!(code, text(&b).unwrap());
        assert!(code.contains("pub struct Button "), "{code}");
        assert!(!code.contains("pub struct Badge "), "{code}");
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
}
