//! Build-time checks of `hx-*` attributes.
#![cfg(all(feature = "experimental-htmx", feature = "experimental-components"))]
#[test]
fn htmx_attributes_are_checked_at_build_time() {
    trybuild::TestCases::new().compile_fail("tests/ui_htmx/*.rs");
}
