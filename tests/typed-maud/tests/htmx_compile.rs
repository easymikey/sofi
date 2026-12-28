//! Build-time checks of `hx-*` attributes.
#![cfg(feature = "htmx")]
#[test]
fn htmx_attributes_are_checked_at_build_time() {
    trybuild::TestCases::new().compile_fail("tests/ui_htmx/*.rs");
}
