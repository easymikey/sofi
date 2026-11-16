//! Error texts name their input, quoted, and suggest a fix when one is clear.

use std::{error::Error, iter::once};

use sofi::{Codegen, Errors, html::Elements};

fn button() -> Elements {
    Elements::new("tests/fixtures/button.json")
}

/// The error text of generating `elements`, or the code when it succeeds.
fn error(elements: &Elements) -> String {
    elements
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|errors| errors.to_string())
}

/// The text of `error` followed by the texts of its causes.
fn chain(error: &(dyn Error + 'static)) -> Vec<String> {
    once(error.to_string()).chain(error.source().map(chain).unwrap_or_default()).collect()
}

/// The chain of each error of `errors`.
fn chains(errors: Errors) -> Vec<Vec<String>> {
    errors.into_iter().map(|error| chain(&error)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_uppercase_glob_suggests_the_lowercase_tag() {
        let shown = button().only(["SL-BUTTON"]).generate().err().map(chains);
        assert_eq!(
            shown,
            Some(vec![vec![
                r#"tag glob "SL-BUTTON" cannot match a tag, did you mean "sl-button"?"#.to_owned(),
                "the glob has 'S', which a custom element name cannot have".to_owned(),
            ]])
        );
    }

    #[test]
    fn a_selection_that_keeps_no_element_is_an_error() {
        assert_eq!(
            error(&button().only(["nope-*"])),
            r#"nothing to generate, no element of "tests/fixtures/button.json" is left after only and except"#
        );
    }

    #[test]
    fn a_manifest_without_elements_says_so() {
        assert_eq!(
            error(&Elements::new("tests/fixtures/empty.json")),
            r#"nothing to generate, "tests/fixtures/empty.json" declares no custom element"#
        );
    }

    #[test]
    fn a_renamed_tag_error_names_the_tag_and_the_rule() {
        assert_eq!(
            error(&button().rename("sl-*", "Acme-*")),
            r#"renaming <sl-button> with "sl-*" = "Acme-*" gives "Acme-button", which is not a custom element name"#
        );
    }

    #[test]
    fn a_placement_error_quotes_the_path() {
        let root = tempfile::tempdir().unwrap();
        let errors = Codegen::file("", button()).check(root.path()).err().map(chains);
        assert_eq!(
            errors,
            Some(vec![vec![r#"cannot place """#.to_owned(), "the path is empty".to_owned()]])
        );
    }
}
