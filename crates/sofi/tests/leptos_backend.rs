//! The leptos backend: the generated code is snapshotted. `just check-backend leptos`
//! compiles it against `leptos`.

#[path = "leptos/common/mod.rs"]
mod common;

use rstest::rstest;
use sofi::leptos::{Codegen, Elements, Leptos};
use sofi::{Backend, Diagnostic, Generated, backend::Unsupported};

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Fixture name (in `tests/leptos/fixtures`).
    #[rstest]
    #[case::clash("clash")]
    #[case::plain("plain")]
    #[case::raw("raw")]
    fn generated_own_code_snapshot(#[case] name: &str) {
        insta::assert_snapshot!(name, code(name));
    }

    /// This crate's fixture `name` (without `.json`).
    fn fixture(name: &str) -> Elements {
        Elements::new(format!("tests/leptos/fixtures/{name}.json"))
    }

    /// The code for this crate's fixture `name`, else the error text.
    fn code(name: &str) -> String {
        common::code(&fixture(name))
    }

    /// The message of an unsupported tag, else why the tag did not parse.
    fn unsupported_tag_message() -> Result<String, String> {
        let tag = "x-0b2".parse().map_err(|error| format!("{error:?}"))?;
        Ok(Diagnostic::Unsupported {
            backend: <Leptos as Backend>::NAME,
            tag,
            what: Unsupported::Tag,
        }
        .to_string())
    }

    #[test]
    fn names_itself_leptos() {
        assert_eq!(<Leptos as Backend>::NAME, "leptos");
        assert_eq!(
            unsupported_tag_message(),
            Ok("<x-0b2> is not a valid Leptos tag, no component markup".to_owned())
        );
    }

    #[test]
    fn placeholder_text_in_a_description_is_an_error_not_a_miscompile() {
        assert_eq!(
            code("placeholder-in-doc"),
            "a doc, a string or a body contains the markup placeholder \
                 __sofi_body_XA_view"
                .to_owned()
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
        let root = std::env::temp_dir().join(format!("leptos-{}", std::process::id()));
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

    fn unused_renames(generated: &Generated) -> usize {
        let unused =
            |diagnostic: &&Diagnostic| matches!(diagnostic, Diagnostic::UnusedRename { .. });
        generated.diagnostics.iter().filter(unused).count()
    }

    fn messages(generated: &Generated) -> Vec<String> {
        generated.diagnostics.iter().map(ToString::to_string).collect()
    }

    /// Both layouts have the same components, snapshotted, with their `view!`
    /// bodies on many lines.
    #[test]
    fn modules_layout_keeps_formatted_view_bodies() {
        let both = one_file_and_modules_components();
        assert_eq!(both.as_ref().map(|(one, modules)| one == modules), Ok(true));
        insta::assert_snapshot!(
            "shoelace_components",
            both.map(|(one, _)| one.unwrap_or_default()).unwrap_or_else(|error| error)
        );
    }

    #[test]
    fn renaming_an_unemitted_dependency_is_a_warning_not_an_error() {
        let elements = fixture("dependent").only(["x-a"]).rename("x-b", "b");
        let unused = elements
            .generate()
            .map(|generated| unused_renames(&generated))
            .map_err(|error| error.to_string());
        assert_eq!(unused, Ok(1));
    }

    #[test]
    fn reports_skipped_names_and_invalid_tags() {
        let found = fixture("bad-names")
            .generate()
            .map(|generated| messages(&generated))
            .map_err(|errors| errors.to_string());
        assert_eq!(
            found,
            Ok(vec![
                "<x-a> \"foo.bar\" is not a leptos markup name, no prop".to_owned(),
                "<x-0b2> is not a valid Leptos tag, no component markup".to_owned(),
            ])
        );
    }

    #[test]
    fn tags_that_splice_code_are_invalid_and_get_no_component() {
        let generated = fixture("injected-tag").generate().map_err(|errors| errors.to_string());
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
        assert!(sofi::obeys_name_law::<Leptos>());
    }
}
