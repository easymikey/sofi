//! Compiles the checked-in dioxus-backend files under `tests/generated/`;
//! `just check-dioxus` builds it.
#[expect(
    missing_docs,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[rustfmt::skip]
#[path = "generated/button.rs"]
pub mod button;
#[expect(
    missing_docs,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[rustfmt::skip]
#[path = "generated/button_acme.rs"]
pub mod button_acme;
#[expect(
    missing_docs,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[rustfmt::skip]
#[path = "generated/clash.rs"]
pub mod clash;
#[expect(
    missing_docs,
    unused_qualifications,
    clippy::clone_on_ref_ptr,
    clippy::let_underscore_must_use,
    clippy::let_underscore_untyped,
    clippy::same_name_method,
    clippy::semicolon_if_nothing_returned,
    clippy::shadow_unrelated,
    reason = "generated code is not yet held to the workspace lints"
)]
#[rustfmt::skip]
#[path = "generated/details.rs"]
pub mod details;
#[expect(
    missing_docs,
    unused_qualifications,
    clippy::let_underscore_must_use,
    clippy::let_underscore_untyped,
    clippy::redundant_clone,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[rustfmt::skip]
#[path = "generated/property.rs"]
pub mod property;
#[expect(
    missing_docs,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[rustfmt::skip]
#[path = "generated/raw.rs"]
pub mod raw;
#[expect(
    missing_docs,
    unused_qualifications,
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
#[rustfmt::skip]
#[path = "generated/shoelace.rs"]
pub mod shoelace;
#[expect(
    missing_docs,
    unused_qualifications,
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
#[rustfmt::skip]
#[path = "generated/shoelace_split/mod.rs"]
pub mod shoelace_split;
#[expect(
    missing_docs,
    unused_qualifications,
    clippy::let_underscore_must_use,
    clippy::let_underscore_untyped,
    clippy::redundant_clone,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[rustfmt::skip]
#[path = "generated/slot_and_property.rs"]
pub mod slot_and_property;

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

/// `x-a` has a `key` attribute and `x-a-props` the component `XAProps2`
/// beside the `XAProps` that `#[component]` makes for `XA`.
///
/// # Errors
///
/// Never; `rsx!` builds the element.
pub fn clash_example() -> Element {
    rsx! {
        clash::components::XA { key_2: "k".to_owned() }
        clash::components::XAProps2 {}
    }
}

/// `x-s` has a slot and a read-write property both named `trigger`: the
/// component prop is the property, the struct field the slot.
///
/// # Errors
///
/// Never; `rsx!` builds the element.
pub fn slot_and_property_example() -> Element {
    rsx! {
        slot_and_property::components::XS { trigger: "open".to_owned() }
    }
}

#[test]
fn a_property_named_like_a_slot_keeps_the_slot_field() {
    let element = slot_and_property::XS { trigger: Some("t".into()), ..Default::default() };
    assert_eq!(
        element.to_string(),
        r#"<x-s><span slot="trigger" style="display:contents">t</span></x-s>"#
    );
}

/// A literal union with characters HTML would escape.
#[test]
fn passes_raw_values() {
    assert_eq!(raw::XAMode::AB.as_str(), "a&<>\"b");
}

/// `x-p` with a read-write property.
///
/// # Errors
///
/// Never; `rsx!` builds the element.
pub fn read_write_property_example() -> Element {
    rsx! {
        property::components::XP { value: "v".to_owned() }
    }
}

/// A named slot is a prop: the element goes into a `slot="prefix"` wrapper.
///
/// # Errors
/// Never; `rsx!` builds the element.
pub fn named_slot_example() -> Element {
    rsx! {
        button::components::SlButton { prefix: rsx! { "icon" }, "Go" }
    }
}
