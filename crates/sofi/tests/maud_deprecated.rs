//! Deprecated items: the maud-backend code.

#[path = "maud/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_code_snapshot() {
        insta::assert_snapshot!("deprecated", common::fixture_code("deprecated"));
    }
}
