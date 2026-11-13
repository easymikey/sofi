#![expect(missing_docs, reason = "the included generated modules carry only upstream docs")]
//! Deprecated elements, attributes, events, slots and CSS names: the
//! generated code compiles without unfulfilled lint expectations.

#[rustfmt::skip]
#[path = "generated/deprecated.rs"] pub mod core;

use sofi_core::html::Elements;

#[test]
fn checked_in_file_is_current() {
    let fresh = Elements::new("tests/fixtures/deprecated.json")
        .generate()
        .map_or_else(|error| error.to_string(), |generated| generated.to_string());
    assert_eq!(fresh, include_str!("generated/deprecated.rs"));
}

#[test]
fn deprecated_events_and_slots_are_documented() {
    let code = include_str!("generated/deprecated.rs");
    assert!(code.contains("No longer fired."), "{code}");
    assert!(code.contains("Deprecated: No longer fired."), "{code}");
    assert!(code.contains(" Deprecated."), "{code}");
}
