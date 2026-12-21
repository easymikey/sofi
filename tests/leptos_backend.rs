use rstest::rstest;
use sofi::leptos::{Elements, Leptos};
use sofi::{Diagnostic, GeneratedModule};

#[cfg(test)]
mod tests {
    use crate::leptos_backend::*;
    use crate::support::parsed;

    /// Snapshot name, fixture name.
    #[rstest]
    #[case::details("details", "details")]
    #[case::button("button", "button")]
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

    #[rstest]
    #[case::decomposed("x-e\u{301}")]
    #[case::emoji("x-\u{1f600}")]
    #[case::invalid_binary_literal("x-0b2")]
    #[case::dotted_number("x-1.2")]
    fn tags_use_the_literal_custom_element_name(#[case] tag: &str) {
        let rename = format!("sl-button={tag}").parse().unwrap();
        let generated = fixture("button").rename([rename]).generate().unwrap();
        assert!(generated.to_string().contains(&format!("leptos::html::custom({tag:?})")));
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

    #[test]
    fn placeholder_text_in_a_description_is_an_error_not_a_miscompile() {
        assert!(code("placeholder-in-doc").ends_with(
            "please report it: a doc, a string or a body contains the markup placeholder \
             __sofi_body_XA_view"
        ));
    }

    fn unused_renames(generated: &GeneratedModule) -> usize {
        let unused =
            |diagnostic: &&Diagnostic| matches!(diagnostic, Diagnostic::UnusedRename { .. });
        generated.diagnostics.iter().filter(unused).count()
    }

    fn messages(generated: &GeneratedModule) -> Vec<String> {
        generated.diagnostics.iter().map(ToString::to_string).collect()
    }

    /// Both layouts have the same components, snapshotted, with their `view!`
    /// bodies on many lines.
    #[test]
    fn modules_layout_keeps_formatted_view_bodies() {
        let components = crate::support::shoelace_components::<Leptos>("view!");
        insta::assert_snapshot!("shoelace_components", components);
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
    fn reports_only_skipped_attribute_names() {
        let skipped_attributes = fixture("bad-names")
            .generate()
            .map(|generated| messages(&generated))
            .map_err(|errors| errors.to_string());
        assert_eq!(
            skipped_attributes,
            Ok(vec!["<x-a> \"foo.bar\" is not a leptos markup name, no prop".to_owned()])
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
            crate::support::components(&generated.to_string()).trim_matches('\n')
        );
    }
}
