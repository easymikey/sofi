//! What generated code and plans refuse to compile; trybuild pins the exact error.

#[test]
fn generated_code_withholds_what_it_promises() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/compile_fail/generated/*.rs");
    cases.pass("tests/compile_pass/*.rs");
}

#[test]
fn plans_refuse_to_compile() {
    trybuild::TestCases::new().compile_fail("tests/compile_fail/plan/*.rs");
}

#[cfg(feature = "maud")]
#[test]
fn maud_elements_refuse_to_compile() {
    trybuild::TestCases::new().compile_fail("tests/compile_fail/maud/*.rs");
}
