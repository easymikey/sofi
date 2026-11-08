#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! A manifest without attributes: the generated file still compiles.

#[path = "generated/bare.rs"] pub mod bare;

use sofi_core::html::Elements;

#[test]
fn checked_in_file_is_current() {
    let fresh = Elements::new("tests/fixtures/bare.json")
        .generate()
        .map_or_else(|error| error.to_string(), |generated| generated.to_string());
    assert_eq!(fresh, include_str!("generated/bare.rs"));
}

#[test]
fn renders_html() {
    assert_eq!(
        bare::XDivider::default().to_string(),
        "<x-divider></x-divider>"
    );
}

#[test]
fn no_declared_slots_take_children() {
    assert_eq!(
        bare::XDivider::new().children("Save").to_string(),
        "<x-divider>Save</x-divider>"
    );
}
