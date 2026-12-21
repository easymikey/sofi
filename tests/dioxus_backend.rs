#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi_test_common::fixture;

    use crate::support::parsed;
    use sofi::dioxus::{Dioxus, Elements};

    #[test]
    fn binding_locals_preserve_manifest_prop_names() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("custom-elements.json");
        fixture::write(
            &manifest,
            r#"{"modules": [{"path": "x.js", "declarations": [{
                "name": "XInput", "customElement": true, "tagName": "x-input",
                "members": [{"kind": "field", "name": "value", "attribute": "value", "type": {"text": "number"}}],
                "attributes": [
                    {"name": "value", "type": {"text": "number"}},
                    {"name": "sofi-binding-host", "type": {"text": "number"}},
                    {"name": "sofi-read-value", "type": {"text": "number"}}
                ],
                "events": [{"name": "input"}]
            }]}]}"#,
        )
        .unwrap();
        let source = Elements::new(manifest).generate().unwrap().to_string();
        assert!(source.contains("sofi_binding_host: Option<f64>"));
        assert!(source.contains("sofi_read_value: Option<f64>"));
        assert!(source.contains("let mut sofi_binding_host_2 = dioxus::prelude::use_signal"));
        assert!(source.contains("sofi_binding_host_2.set("));
        assert!(source.contains("let sofi_read_value_2 = dioxus::prelude::use_callback"));
        assert!(source.contains("Some(sofi_read_value_2)"));
    }

    /// Snapshot name, fixture name.
    #[rstest]
    #[case::details("details", "details")]
    #[case::button("button", "button")]
    fn generated_code_snapshot(#[case] snapshot: &str, #[case] name: &str) {
        insta::assert_snapshot!(
            snapshot,
            crate::support::code(&crate::support::fixture::<Dioxus>(name))
        );
    }

    #[rstest]
    #[case::details("details")]
    #[case::button("button")]
    #[case::shoelace("shoelace-2.20.1")]
    fn generating_twice_gives_equal_text(#[case] name: &str) {
        let elements = crate::support::fixture::<Dioxus>(name);
        assert!(
            crate::support::code(&elements) == crate::support::code(&elements),
            "nondeterministic: {name}"
        );
    }

    #[test]
    fn generated_renamed_code_snapshot() {
        let elements = crate::support::fixture::<Dioxus>("button").rename(parsed(["sl-*=acme-*"]));
        insta::assert_snapshot!("button_acme", crate::support::code(&elements));
    }

    /// Snapshot name, fixture name (in `fixtures`).
    #[rstest]
    #[case::clash("clash", "clash")]
    #[case::plain("plain", "plain")]
    #[case::raw("raw", "raw")]
    #[case::property("property", "property")]
    #[case::slot_and_property("slot_and_property", "slot-and-property")]
    fn generated_own_code_snapshot(#[case] snapshot: &str, #[case] name: &str) {
        insta::assert_snapshot!(snapshot, code(name));
    }

    /// The code for this crate's fixture `name`, else the error text.
    fn code(name: &str) -> String {
        crate::support::code(&Elements::new(format!("fixtures/{name}.json")))
    }

    /// Both layouts have the same components, snapshotted, with their `rsx!`
    /// bodies on many lines.
    #[test]
    fn modules_layout_keeps_formatted_rsx_bodies() {
        let components = crate::support::shoelace_components::<Dioxus>("rsx!");
        insta::assert_snapshot!("shoelace_components", components);
    }

    #[test]
    fn emits_literal_tag_and_attribute_names() {
        let generated = Elements::new("fixtures/bad-names.json").generate().unwrap();
        assert!(generated.diagnostics.is_empty(), "{:?}", generated.diagnostics);
        let code = generated.to_string();
        assert!(code.contains("const TAG_NAME: &str = \"x-0b2\";"));
        assert!(code.contains("\"foo.bar\":"));
    }
}
