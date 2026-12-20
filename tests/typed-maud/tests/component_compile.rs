//! Build-time checks of `#[component]` props.
#![cfg(feature = "experimental-components")]
#[test]
fn component_props_are_checked_at_build_time() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
