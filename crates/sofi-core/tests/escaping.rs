#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]
//! Enum values stay raw; only the HTML `Display` path escapes them, so the
//! client backends hand the DOM unescaped text.

use generated::escaping::{XA, XALoose, XAMode};
use sofi_core::html::Elements;

pub mod generated {
    #[path = "../generated/escaping.rs"] pub mod escaping;
}

#[test]
fn checked_in_file_is_current() -> Result<(), Box<dyn std::error::Error>> {
    assert!(
        Elements::new("tests/fixtures/escaping.json")
            .generate()?
            .to_string()
            == include_str!("generated/escaping.rs"),
        "generated file is stale"
    );
    Ok(())
}

#[test]
fn literal_enums_keep_raw_values() {
    assert_eq!(XAMode::AB.as_str(), "a&<>\"b");
    assert_eq!(XALoose::AB.to_string(), "a&<>\"b");
}

#[test]
fn html_output_escapes_enum_values() {
    assert_eq!(
        XA::new().mode(XAMode::AB).to_string(),
        r#"<x-a mode="a&amp;&lt;&gt;&quot;b"></x-a>"#
    );
    assert_eq!(
        XA::new().loose(XALoose::AB).to_string(),
        r#"<x-a loose="a&amp;&lt;&gt;&quot;b"></x-a>"#
    );
}
