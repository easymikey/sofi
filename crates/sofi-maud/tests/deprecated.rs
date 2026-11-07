#![expect(
    missing_docs,
    reason = "the included generated module carries only upstream docs"
)]
//! Deprecated items: the maud-backend code compiles without unfulfilled lint
//! expectations and is current.

mod common;

#[path = "generated/deprecated.rs"] pub mod maud;

#[test]
fn checked_in_file_is_current() {
    assert_eq!(
        common::fixture_code("deprecated"),
        include_str!("generated/deprecated.rs")
    );
}
