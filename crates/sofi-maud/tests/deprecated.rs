//! Deprecated items: the checked-in maud-backend code is current.

mod common;

#[test]
fn checked_in_file_is_current() {
    assert_eq!(common::fixture_code("deprecated"), include_str!("generated/deprecated.rs"));
}
