//! Verifies that validated newtypes cannot be forged with struct literals.

#[cfg(test)]
mod tests {
    #[cfg(feature = "config")]
    #[test]
    fn rejects_forged_newtype_constructors() {
        trybuild::TestCases::new().compile_fail("tests/compile_fail/*.rs");
    }
}
