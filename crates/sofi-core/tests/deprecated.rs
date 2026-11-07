#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Deprecated elements, attributes, events, slots and CSS names: the
//! generated code compiles without unfulfilled lint expectations.

#[path = "generated/deprecated.rs"] pub mod core;

const FIXTURE: &str = include_str!("fixtures/deprecated.json");

#[test]
fn checked_in_file_is_current() {
    let fresh = sofi_core::generate_with(
        FIXTURE,
        "tests/fixtures/deprecated.json",
        &sofi_core::Options::default(),
    )
    .map_or_else(|error| error.to_string(), |generated| generated.code);
    assert_eq!(fresh, include_str!("generated/deprecated.rs"));
}

#[test]
fn deprecated_events_and_slots_are_documented() {
    let code = include_str!("generated/deprecated.rs");
    assert!(code.contains("No longer fired."), "{code}");
    assert!(code.contains("Deprecated: No longer fired."), "{code}");
    assert!(code.contains(" Deprecated."), "{code}");
}
