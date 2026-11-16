//! The maud example of `readme.md` compiles; the `readme` test checks
//! that every Rust block is compiled somewhere.

#[expect(clippy::disallowed_methods, reason = "maud::html! expands to String::push_str")]
#[rustfmt::skip]
#[path = "maud/readme/maud.rs"]
mod maud_example;
