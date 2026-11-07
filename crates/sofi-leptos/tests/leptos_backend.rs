//! The leptos backend: checked-in files are current. `just check-leptos`
//! compiles them against `leptos`.

mod common;

use sofi_core::{Backend as _, Diagnostic};
use sofi_leptos::LeptosBackend;

/// Fixture name, checked-in leptos-backend file.
const FIXTURES: [(&str, &str); 3] = [
    ("details", include_str!("generated/details.rs")),
    ("button", include_str!("generated/button.rs")),
    ("shoelace-2.20.1", include_str!("generated/shoelace.rs")),
];

#[test]
fn checked_in_files_are_current() {
    let stale: Vec<&str> = FIXTURES
        .into_iter()
        .filter(|(name, checked_in)| common::fixture_code(name) != *checked_in)
        .map(|(name, _)| name)
        .collect();
    assert!(stale.is_empty(), "stale generated files: {stale:?}");
}

#[test]
fn checked_in_renamed_file_is_current() {
    let options = sofi_core::Options {
        backend: &LeptosBackend,
        tag_prefix_from: "sl-",
        tag_prefix_to: "acme-",
        ..sofi_core::Options::default()
    };
    assert!(
        common::fixture_code_with("button", &options)
            == include_str!("generated/button_acme.rs"),
        "stale generated file: button_acme.rs"
    );
}

fn generate(
    json: &str,
    split: sofi_core::Split,
) -> Result<sofi_core::Generated, String> {
    let options = sofi_core::Options {
        split,
        backend: &LeptosBackend,
        ..sofi_core::Options::default()
    };
    sofi_core::generate_with(json, "x.json", &options)
        .map_err(|error| error.to_string())
}

fn code(json: &str) -> String {
    generate(json, sofi_core::Split::Off)
        .map_or_else(|error| error, |generated| generated.code)
}

#[test]
fn names_itself_leptos() {
    assert_eq!(LeptosBackend.name(), "leptos");
    let diagnostic = Diagnostic::InvalidMarkupTag {
        backend: LeptosBackend.name(),
        tag: "x-\"c".to_owned(),
    };
    assert!(diagnostic.to_string().contains("Leptos"), "{diagnostic}");
}

/// A description that spells the placeholder of the body of `XA`.
const PLACEHOLDER_IN_DOC: &str = r#"{"modules": [{"path": "a.js", "declarations": [
    {"name": "A", "customElement": true, "tagName": "x-a",
     "description": "see __sofi_body_XA_view"}
]}]}"#;

#[test]
fn placeholder_text_in_a_description_is_an_error_not_a_miscompile() {
    assert_eq!(
        generate(PLACEHOLDER_IN_DOC, sofi_core::Split::Off)
            .map(|generated| generated.code),
        Err("a doc, a string or a body contains the markup placeholder \
             __sofi_body_XA_view"
            .to_owned())
    );
}

#[test]
fn rejects_split() {
    assert_eq!(
        generate(&common::fixture_json("shoelace-2.20.1"), sofi_core::Split::Modules)
            .err(),
        Some(
            "split output is not supported for the Leptos backend; write one file (drop \
             --split / Builder::split)"
                .to_owned()
        )
    );
}

/// `x-a` with an attribute that is no markup name, and an invalid tag.
const BAD_NAMES: &str = r#"{"modules": [{"path": "x.js", "declarations": [
    {"name": "XA", "customElement": true, "tagName": "x-a",
     "attributes": [{"name": "foo.bar", "type": {"text": "string"}}]},
    {"name": "XC", "customElement": true, "tagName": "x-\"c"}
]}]}"#;

#[test]
fn reports_skipped_names_and_invalid_tags() {
    let messages = generate(BAD_NAMES, sofi_core::Split::Off).map(|generated| {
        generated
            .diagnostics
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    });
    assert_eq!(
        messages,
        Ok(vec![
            "<x-a> foo.bar is not a leptos markup name, no prop".to_owned(),
            "<x-\"c> is not a valid Leptos tag, no component markup".to_owned(),
        ])
    );
}

/// `x-a` with a `key` attribute and `x-a-props`: the component `XA` makes
/// `XAProps`.
const CLASH: &str = r#"{"modules": [{"path": "a.js", "declarations": [
    {"name": "A", "customElement": true, "tagName": "x-a",
     "attributes": [{"name": "key", "type": {"text": "string"}}]},
    {"name": "B", "customElement": true, "tagName": "x-a-props"}
]}]}"#;

#[test]
fn reserved_names_do_not_clash() {
    let code = code(CLASH);
    assert!(!code.contains("pub struct XAProps {"), "{code}");
}

/// A literal union with characters HTML would escape.
const RAW: &str = r#"{"modules": [{"path": "x.js", "declarations": [
    {"name": "XA", "customElement": true, "tagName": "x-a",
     "attributes": [{"name": "mode", "type": {"text": "'a&<>\"b' | 'c'"}}]}
]}]}"#;

#[test]
fn passes_raw_values() {
    let code = code(RAW);
    assert!(!code.contains("a&amp;"), "{code}");
}
