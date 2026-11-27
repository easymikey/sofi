use rstest::rstest;
use sofi::leptos::{Codegen, Elements, Leptos};
use sofi::{Backend, Diagnostic, Generated, backend::Unsupported};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::parsed;

    /// Snapshot name, fixture name.
    #[rstest]
    #[case::details("details", "details")]
    #[case::button("button", "button")]
    #[case::shoelace("shoelace", "shoelace-2.20.1")]
    fn generated_code_snapshot(#[case] snapshot: &str, #[case] name: &str) {
        insta::assert_snapshot!(
            snapshot,
            crate::support::code(&crate::support::fixture::<Leptos>(name))
        );
    }

    #[rstest]
    #[case::details("details")]
    #[case::button("button")]
    #[case::shoelace("shoelace-2.20.1")]
    fn generating_twice_gives_equal_text(#[case] name: &str) {
        let elements = crate::support::fixture::<Leptos>(name);
        assert!(
            crate::support::code(&elements) == crate::support::code(&elements),
            "nondeterministic: {name}"
        );
    }

    #[test]
    fn generated_renamed_code_snapshot() {
        let elements = crate::support::fixture::<Leptos>("button").rename(parsed(["sl-*=acme-*"]));
        insta::assert_snapshot!("button_acme", crate::support::code(&elements));
    }

    /// Fixture name (in `fixtures`).
    #[rstest]
    #[case::clash("clash")]
    #[case::plain("plain")]
    #[case::raw("raw")]
    fn generated_own_code_snapshot(#[case] name: &str) {
        insta::assert_snapshot!(name, code(name));
    }

    /// This crate's fixture `name` (without `.json`).
    fn fixture(name: &str) -> Elements {
        Elements::new(format!("fixtures/{name}.json"))
    }

    /// The code for this crate's fixture `name`, else the error text.
    fn code(name: &str) -> String {
        crate::support::code(&fixture(name))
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
        assert!(code("placeholder-in-doc").ends_with(
            "please report it: a doc, a string or a body contains the markup placeholder \
             __sofi_body_XA_view"
        ));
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
        let elements = fixture("dependent").only(parsed(["x-a"])).rename(parsed(["x-b=b"]));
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
    fn skips_inline_handler_attributes_and_preserves_callbacks() {
        let generated = fixture("leptos-inline-handler-attributes").generate().unwrap();
        assert_eq!(
            messages(&generated),
            [
                "<x-switch> \"onclick\" is not a leptos markup name, no prop",
                "<x-switch> \"oNLoad\" is not a leptos markup name, no prop",
                "<x-switch> \"once\" is not a leptos markup name, no prop",
            ]
        );
        insta::assert_snapshot!(
            "leptos_inline_handler_attributes",
            components(&generated.to_string()).unwrap().trim_matches('\n')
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
    fn braces_in_attribute_and_slot_names_are_reported_and_leave_no_code() {
        let generated = fixture("brace-names").generate().unwrap();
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
        assert!(code.contains("<span slot=\"fine\""), "{code}");
    }

    #[test]
    fn element_structs_have_no_setters() {
        let button = crate::support::code(&crate::support::fixture::<Leptos>("button"));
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
        assert!(sofi::__private::obeys_name_law::<Leptos>());
    }
}
