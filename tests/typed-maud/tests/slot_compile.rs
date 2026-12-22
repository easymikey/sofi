//! Build-time checks of `slot="..."` attributes against CEM slot declarations.
#[test]
fn invalid_slots_fail_at_compile_time() {
    trybuild::TestCases::new().compile_fail("tests/ui_slot/*.rs");
}
