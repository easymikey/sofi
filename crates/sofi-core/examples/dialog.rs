//! A binary crate that includes a generated file with several elements and
//! events: clippy finds nothing in the generated code under `-D warnings`.
#![expect(
    unreachable_pub,
    clippy::struct_excessive_bools,
    reason = "the workspace denies these; default lints do not"
)]

mod elements {
    include!("../tests/generated/scripts_dialog.rs");
}

fn main() {
    drop(elements::SlDialog::new().to_string());
}
