//! The dioxus backend: checked-in files are current. `just check-dioxus`
//! compiles them against `dioxus`.

mod common;

use sofi_core::{Backend as _, Diagnostic};
use sofi_dioxus::DioxusBackend;

/// Fixture name, checked-in dioxus-backend file.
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
        backend: &DioxusBackend,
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
        backend: &DioxusBackend,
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
fn names_itself_dioxus() {
    assert_eq!(DioxusBackend.name(), "dioxus");
    let diagnostic = Diagnostic::InvalidMarkupTag {
        backend: DioxusBackend.name(),
        tag: "x-\"c".to_owned(),
    };
    assert_eq!(
        diagnostic.to_string(),
        "<x-\"c> is not a valid Dioxus tag, no component markup"
    );
}

#[test]
fn rejects_split() {
    assert_eq!(
        generate(&common::fixture_json("shoelace-2.20.1"), sofi_core::Split::Modules)
            .err(),
        Some(
            "split output is not supported for the Dioxus backend; write one file (drop \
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
fn reports_invalid_tags_only() {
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
            "<x-\"c> is not a valid Dioxus tag, no component markup".to_owned()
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
    assert!(code.contains("key_2: Option<String>"), "{code}");
    assert!(!code.contains("key: Option"), "{code}");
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

/// `x-p` with a read-write property: renders set it only when it changed.
const PROPERTY: &str = r#"{"modules": [{"path": "p.js", "declarations": [
    {"name": "P", "customElement": true, "tagName": "x-p",
     "members": [{"kind": "field", "name": "value", "type": {"text": "string"}}]}
]}]}"#;

#[test]
fn properties_are_set_only_when_changed() {
    let code = code(PROPERTY);
    assert!(code.contains("js_sys::Object::is(value, last)"), "{code}");
    assert!(!code.contains("use_signal"), "{code}");
}

/// `x-s` with a slot and a read-write property both named `trigger`.
const SLOT_AND_PROPERTY: &str = r#"{"modules": [{"path": "s.js", "declarations": [
    {"name": "S", "customElement": true, "tagName": "x-s",
     "slots": [{"name": "trigger"}],
     "members": [{"kind": "field", "name": "trigger", "type": {"text": "string"}}]}
]}]}"#;

#[test]
fn a_property_named_like_a_slot_does_not_rename_the_slot_field() {
    let code = code(SLOT_AND_PROPERTY);
    assert!(code.contains("pub trigger: Option<Html>"), "{code}");
    assert!(code.contains("trigger: Option<String>,"), "{code}");
    assert!(!code.contains("trigger_slot"), "{code}");
    assert!(!code.contains("trigger_2"), "{code}");
}
