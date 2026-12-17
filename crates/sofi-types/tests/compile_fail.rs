//! What the shared types refuse to compile: a newtype built by hand,
//! without its parser.

#[cfg(test)]
mod forging {
    #[cfg(feature = "config")]
    #[test]
    fn newtypes_refuse_forging() {
        trybuild::TestCases::new().compile_fail("tests/compile_fail/*.rs");
    }
}
