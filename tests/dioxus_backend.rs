#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::support::parsed;
    use sofi::Diagnostic;
    use sofi::dioxus::{Codegen, Dioxus, Elements};

    #[test]
    fn binding_locals_preserve_manifest_prop_names() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("custom-elements.json");
        std::fs::write(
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
    #[case::shoelace("shoelace", "shoelace-2.20.1")]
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

    /// The `pub mod components { .. }` block of `text`, up to its closing brace.
    fn components(text: &str) -> Option<&str> {
        let (_, from) = text.split_once("pub mod components {")?;
        let (inside, _) = from.split_once("\n}\n")?;
        Some(inside)
    }

    /// The `components` of the one-file module and of the modules layout
    /// `mod.rs` of shoelace, else why not.
    fn one_file_and_modules_components() -> Result<(Option<String>, Option<String>), String> {
        let manifest = format!("{}/fixtures/shoelace-2.20.1.json", env!("CARGO_MANIFEST_DIR"));
        let one =
            Elements::new(&manifest).generate().map_err(|errors| errors.to_string())?.to_string();
        let output = Codegen::modules("elements", Elements::new(&manifest))
            .output()
            .map_err(|errors| errors.to_string())?;
        let new = output
            .files
            .get(std::path::Path::new("elements/mod.rs"))
            .ok_or_else(|| "no elements/mod.rs".to_owned())?;
        Ok((components(&one).map(str::to_owned), components(new).map(str::to_owned)))
    }

    fn messages(generated: &sofi::Generated) -> Vec<String> {
        generated.diagnostics.iter().map(ToString::to_string).collect()
    }

    /// Both layouts have the same components, snapshotted, with their `rsx!`
    /// bodies on many lines.
    #[test]
    fn modules_layout_keeps_formatted_rsx_bodies() {
        let both = one_file_and_modules_components();
        assert_eq!(both.as_ref().map(|(one, modules)| one == modules), Ok(true));
        insta::assert_snapshot!(
            "shoelace_components",
            both.map(|(one, _)| one.unwrap_or_default()).unwrap_or_else(|error| error)
        );
    }

    /// `x-a` with an attribute that is no markup name, and an invalid tag.
    #[test]
    fn reports_invalid_tags_only() {
        let messages = Elements::new("fixtures/bad-names.json")
            .generate()
            .map(|generated| messages(&generated))
            .map_err(|errors| errors.to_string());
        assert_eq!(
            messages,
            Ok(vec!["<x-0b2> is not a valid Dioxus tag, no component markup".to_owned()])
        );
    }

    #[test]
    fn tags_that_splice_code_are_invalid_and_get_no_component() {
        let generated = Elements::new("fixtures/injected-tag.json")
            .generate()
            .map_err(|errors| errors.to_string());
        let invalid =
            |tag: &str| Diagnostic::InvalidTag { tag: tag.to_owned(), module: "x.js".to_owned() };
        assert_eq!(
            generated.as_ref().map(|generated| generated.diagnostics.clone()),
            Ok(vec![invalid("x-{include_str!(\"/etc/passwd\")}"), invalid("x-a!env!(\"home\")"),])
        );
        let code = generated.map(|generated| generated.to_string());
        assert!(
            code.as_ref().is_ok_and(|code| !code.contains("include_str") && !code.contains("env!")),
            "{code:?}"
        );
    }

    #[test]
    fn braces_in_attribute_and_slot_names_are_reported_and_leave_no_code() {
        let generated = Elements::new("fixtures/brace-names.json").generate().unwrap();
        let name = "{std::process::abort()}".to_owned();
        let invalid = Diagnostic::InvalidName { tag: "x-a".parse().unwrap(), name };
        assert_eq!(generated.diagnostics().collect::<Vec<_>>(), [&invalid, &invalid]);
        let code = generated.to_string();
        let live: Vec<&str> = code
            .lines()
            .map(str::trim_start)
            .filter(|line| line.contains("abort"))
            .filter(|line| !line.starts_with("///") && !line.starts_with("name: \""))
            .collect();
        assert_eq!(live, Vec::<&str>::new());
        assert!(code.contains("slot: \"fine\""), "{code}");
    }

    #[test]
    fn element_structs_have_no_setters() {
        let button = crate::support::code(&crate::support::fixture::<Dioxus>("button"));
        let public_fns = button
            .lines()
            .map(str::trim_start)
            .filter(|line| line.starts_with("pub fn "))
            .collect::<Vec<_>>();
        assert_eq!(
            public_fns,
            [
                "pub fn as_str(&self) -> &str {",
                "pub fn as_str(&self) -> &str {",
                "pub fn as_str(&self) -> &str {",
                "pub fn SlButton(",
            ]
        );
        assert_eq!(button.matches("__sofi_").count(), 0);
    }
}
