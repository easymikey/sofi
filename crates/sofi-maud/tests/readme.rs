#![expect(missing_docs, reason = "the included generated module carries only upstream docs")]
//! The maud example of `readme.md` compiles; sofi-core's `readme` test checks
//! that every Rust block is compiled somewhere.

#[rustfmt::skip]
#[path = "readme/maud.rs"]
pub mod maud_example;
