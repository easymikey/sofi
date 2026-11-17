//! The dioxus backend: the generated code is snapshotted and generation is
//! deterministic. `just check-backend dioxus` compiles it against `dioxus`.

#[path = "dioxus/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::common;
    use rstest::rstest;
    use sofi::dioxus::{Codegen, Dioxus, Elements};
    use sofi::{Backend, Diagnostic, backend::Unsupported};

    /// Snapshot name, fixture name.
    #[rstest]
    #[case::details("details", "details")]
    #[case::button("button", "button")]
    #[case::shoelace("shoelace", "shoelace-2.20.1")]
    fn generated_code_snapshot(#[case] snapshot: &str, #[case] name: &str) {
        insta::assert_snapshot!(snapshot, common::code(&common::core_fixture(name)));
    }

    #[rstest]
    #[case::details("details")]
    #[case::button("button")]
    #[case::shoelace("shoelace-2.20.1")]
    fn generating_twice_gives_equal_text(#[case] name: &str) {
        let elements = common::core_fixture(name);
        assert!(common::code(&elements) == common::code(&elements), "nondeterministic: {name}");
    }

    #[test]
    fn generated_renamed_code_snapshot() {
        let elements = common::core_fixture("button").rename("sl-*", "acme-*");
        insta::assert_snapshot!("button_acme", common::code(&elements));
    }

    /// Snapshot name, fixture name (in `tests/dioxus/fixtures`).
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
        common::code(&Elements::new(format!("tests/dioxus/fixtures/{name}.json")))
    }

    /// The message of an unsupported tag, else why the tag did not parse.
    fn unsupported_tag_message() -> Result<String, String> {
        let tag = "x-0b2".parse().map_err(|error| format!("{error:?}"))?;
        Ok(Diagnostic::Unsupported {
            backend: <Dioxus as Backend>::NAME,
            tag,
            what: Unsupported::Tag,
        }
        .to_string())
    }

    #[test]
    fn names_itself_dioxus() {
        assert_eq!(<Dioxus as Backend>::NAME, "dioxus");
        assert_eq!(
            unsupported_tag_message(),
            Ok("<x-0b2> is not a valid Dioxus tag, no component markup".to_owned())
        );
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
        let manifest =
            format!("{}/tests/fixtures/shoelace-2.20.1.json", env!("CARGO_MANIFEST_DIR"));
        let root = std::env::temp_dir().join(format!("dioxus-{}", std::process::id()));
        let one =
            Elements::new(&manifest).generate().map_err(|errors| errors.to_string())?.to_string();
        let effects = Codegen::modules("elements", Elements::new(&manifest))
            .check(&root)
            .map_err(|errors| errors.to_string())?;
        let new = effects
            .iter()
            .filter_map(|effect| serde_json::to_value(effect).ok())
            .find(is_modules_write)
            .and_then(|effect| pointer_str(&effect, "/new").map(str::to_owned))
            .ok_or_else(|| "no write of elements/mod.rs".to_owned())?;
        Ok((components(&one).map(str::to_owned), components(&new).map(str::to_owned)))
    }

    fn pointer_str<'a>(effect: &'a serde_json::Value, pointer: &str) -> Option<&'a str> {
        effect.pointer(pointer).and_then(serde_json::Value::as_str)
    }

    fn is_modules_write(effect: &serde_json::Value) -> bool {
        pointer_str(effect, "/kind") == Some("write")
            && pointer_str(effect, "/path").is_some_and(|path| path.ends_with("elements/mod.rs"))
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
        let messages = Elements::new("tests/dioxus/fixtures/bad-names.json")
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
        let generated = Elements::new("tests/dioxus/fixtures/injected-tag.json")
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
    fn element_structs_have_no_setters() {
        let button = common::code(&common::core_fixture("button"));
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

    #[test]
    fn the_backend_name_obeys_the_law() {
        assert!(sofi::obeys_name_law::<Dioxus>());
    }
}
