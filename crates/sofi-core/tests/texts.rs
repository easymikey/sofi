//! Error texts name their input, quoted, and suggest a fix when one is clear.
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]

use sofi_core::{Plan, html::Elements};

type Test = Result<(), Box<dyn std::error::Error>>;

fn button() -> Elements {
    Elements::new("tests/fixtures/button.json")
}

/// The error text of generating `elements`, or the code when it succeeds.
fn error(elements: &Elements) -> String {
    elements.generate().map_or_else(
        |errors| errors.to_string(),
        |generated| generated.to_string(),
    )
}

#[test]
fn an_uppercase_glob_suggests_the_lowercase_tag() {
    assert_eq!(
        error(&button().only(["SL-BUTTON"])),
        r#"tag glob "SL-BUTTON" has 'S', which a custom element name cannot have; did you mean "sl-button"?"#
    );
}

#[test]
fn a_selection_that_keeps_no_element_is_an_error() {
    assert_eq!(
        error(&button().only(["nope-*"])),
        r#"nothing to generate: no element of "tests/fixtures/button.json" is left after only and except"#
    );
}

#[test]
fn a_manifest_without_elements_says_so() {
    assert_eq!(
        error(&Elements::new("tests/fixtures/empty.json")),
        r#"nothing to generate: "tests/fixtures/empty.json" declares no custom element"#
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
fn a_placement_error_quotes_the_path() -> Test {
    let root = tempfile::tempdir()?;
    let errors = Plan::file("", button())
        .check(root.path())
        .map(|_| String::new())
        .map_err(|errors| errors.to_string());
    assert_eq!(errors, Err(r#"cannot place "": is empty"#.to_owned()));
    Ok(())
}
