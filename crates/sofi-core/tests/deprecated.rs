#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Deprecated elements, attributes, events, slots and CSS names: the
//! generated code compiles without unfulfilled lint expectations.

#[path = "generated/deprecated.rs"] pub mod core;
#[path = "generated/maud/deprecated.rs"] pub mod maud;

const FIXTURE: &str = include_str!("fixtures/deprecated.json");

#[test]
fn checked_in_files_are_current() {
    for (backend, expected) in [
        (
            sofi_core::Backend::Core,
            include_str!("generated/deprecated.rs"),
        ),
        (
            sofi_core::Backend::Maud,
            include_str!("generated/maud/deprecated.rs"),
        ),
    ] {
        let options = sofi_core::Options {
            backend,
            ..sofi_core::Options::default()
        };
        let fresh = sofi_core::generate_with(
            FIXTURE,
            "tests/fixtures/deprecated.json",
            &options,
        )
        .map_or_else(|error| error.to_string(), |generated| generated.code);
        assert_eq!(fresh, expected);
    }
}

#[test]
fn deprecated_events_and_slots_are_documented() {
    let code = include_str!("generated/deprecated.rs");
    assert!(code.contains("No longer fired."), "{code}");
    assert!(code.contains("Deprecated: No longer fired."), "{code}");
    assert!(code.contains(" Deprecated."), "{code}");
}
