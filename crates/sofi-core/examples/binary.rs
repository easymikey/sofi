//! A binary crate that includes a generated file and uses one element: it
//! builds under `-D warnings` without any `allow` in the user's code.
#![expect(
    unreachable_pub,
    reason = "the workspace denies unreachable_pub; default lints do not"
)]

mod elements {
    include!("../tests/generated/button.rs");
}

fn main() {
    drop(elements::SlButton::new().to_string());
}
