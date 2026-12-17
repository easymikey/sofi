//! What a plan refuses to compile: an effect out of order, or twice, a plan
//! used after it moved, and an answer of the world made by hand.

#[cfg(feature = "cli")]
#[test]
fn plans_refuse_to_compile() {
    trybuild::TestCases::new().compile_fail("tests/compile_fail/*.rs");
}
