#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! A manifest without attributes: the generated file still compiles.

#[path = "generated/bare.rs"] pub mod bare;

const FIXTURE: &str = include_str!("fixtures/bare.json");

#[test]
fn checked_in_file_is_current() {
    let fresh = sofi_core::generate(FIXTURE, "tests/fixtures/bare.json", None)
        .unwrap_or_else(|error| error.to_string());
    assert_eq!(fresh, include_str!("generated/bare.rs"));
}

#[test]
fn renders_html() {
    assert_eq!(
        bare::XDivider::default().to_string(),
        "<x-divider></x-divider>"
    );
}
