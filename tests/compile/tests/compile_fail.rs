//! Compile-time guarantees for generated code and plans.

#[test]
fn invalid_uses_fail_to_compile() {
    // Keep passing controls in ordinary tests so trybuild can check these cases in one batch.
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/compile_fail/generated/*.rs");
    cases.compile_fail("tests/compile_fail/plan/*.rs");
    #[cfg(feature = "maud")]
    cases.compile_fail("tests/compile_fail/maud/*.rs");
}

#[test]
#[deny(deprecated)]
fn non_deprecated_variant_is_clean() {
    use sofi_compile_tests::for_html::deprecated::{XNew, XNewVariant};

    let _ = XNew::new().variant(XNewVariant::A);
}
