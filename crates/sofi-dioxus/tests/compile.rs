//! Compiles the checked-in dioxus-backend files under `tests/generated/`;
//! `just check-dioxus` builds it.
#[expect(
    missing_docs,
    clippy::allow_attributes,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/button.rs"]
pub mod button;
#[expect(
    missing_docs,
    clippy::allow_attributes,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/button_acme.rs"]
pub mod button_acme;
#[expect(
    missing_docs,
    unused_qualifications,
    clippy::allow_attributes,
    clippy::clone_on_ref_ptr,
    clippy::let_underscore_must_use,
    clippy::let_underscore_untyped,
    clippy::same_name_method,
    clippy::semicolon_if_nothing_returned,
    clippy::shadow_unrelated,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/details.rs"]
pub mod details;
#[expect(
    missing_docs,
    unused_qualifications,
    clippy::allow_attributes,
    clippy::clone_on_copy,
    clippy::clone_on_ref_ptr,
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::let_underscore_must_use,
    clippy::let_underscore_untyped,
    clippy::redundant_clone,
    clippy::same_name_method,
    clippy::semicolon_if_nothing_returned,
    clippy::shadow_unrelated,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    clippy::useless_conversion,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/shoelace.rs"]
pub mod shoelace;
#[expect(
    missing_docs,
    unused_qualifications,
    clippy::allow_attributes,
    clippy::clone_on_copy,
    clippy::clone_on_ref_ptr,
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::let_underscore_must_use,
    clippy::let_underscore_untyped,
    clippy::redundant_clone,
    clippy::same_name_method,
    clippy::semicolon_if_nothing_returned,
    clippy::shadow_unrelated,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    clippy::useless_conversion,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/shoelace_split/mod.rs"]
pub mod shoelace_split;

/// The readme example.
#[rustfmt::skip] // keeps the example verbatim with the readme
#[path = "compile/readme.rs"] pub mod readme;

use dioxus::prelude::*;

/// A generated component used from user code.
#[component]
pub fn Example() -> Element {
    rsx! {
        button::components::SlButton { variant: button::SlButtonVariant::Danger, disabled: true, "Go" }
    }
}

/// Setting a read-write JS property of a generated component.
///
/// # Errors
///
/// Never; `rsx!` builds the element.
pub fn property_example(invalid: bool) -> Element {
    rsx! {
        shoelace::components::SlButton { invalid, "Go" }
    }
}

/// The modules layout: the component is in `mod.rs`, its variant type in the
/// element file.
///
/// # Errors
///
/// Never; `rsx!` builds the element.
pub fn modules_example() -> Element {
    rsx! {
        shoelace_split::components::SlButton { variant: shoelace_split::SlButtonVariant::Danger, "Go" }
    }
}
