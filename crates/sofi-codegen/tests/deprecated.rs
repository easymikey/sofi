//! Deprecated elements, attributes, events, slots and CSS names: the checked-in
//! file is current and documents them.

use sofi_codegen::html::Elements;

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
