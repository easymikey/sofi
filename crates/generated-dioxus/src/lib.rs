//! The checked-in files sofi generates for the dioxus backend, compiled under looser lints.

#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/button.rs"]
pub mod button;
#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/button_acme.rs"]
pub mod button_acme;
#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/clash.rs"]
pub mod clash;
#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/details.rs"]
pub mod details;
#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/property.rs"]
pub mod property;
#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/plain.rs"]
pub mod plain;
#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/raw.rs"]
pub mod raw;
#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/shoelace.rs"]
pub mod shoelace;
#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/shoelace_split/mod.rs"]
pub mod shoelace_split;
#[rustfmt::skip]
#[path = "../../sofi-dioxus/tests/generated/slot_and_property.rs"]
pub mod slot_and_property;

/// The readme example.
#[rustfmt::skip] // keeps the example verbatim with the readme
pub mod readme;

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
    let element = slot_and_property::XS {
        trigger: Some(slot_and_property::Slotted::Markup("t".into())),
        ..Default::default()
    };
    assert_eq!(
        element.to_string(),
        r#"<x-s><span slot="trigger" style="display:contents">t</span></x-s>"#
    );
}

#[test]
fn an_element_in_a_slot_carries_the_slot_itself() {
    use slot_and_property::Slottable;
    let element = slot_and_property::XS {
        trigger: Some(slot_and_property::XS::default().in_slot("trigger")),
        ..Default::default()
    };
    assert_eq!(element.to_string(), r#"<x-s><x-s slot="trigger"></x-s></x-s>"#);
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

/// A named slot is a prop: the element carries `slot` itself, free content goes
/// into a `slot="prefix"` wrapper through `prefix_markup`.
///
/// # Errors
/// Never; `rsx!` builds the element.
pub fn named_slot_example() -> Element {
    rsx! {
        button::components::SlButton {
            prefix: rsx! { button::components::SlButton { slot: "prefix", "icon" } },
            "Go"
        }
    }
}

/// Free content in a named slot keeps the wrapper.
///
/// # Errors
/// Never; `rsx!` builds the element.
pub fn named_slot_markup_example() -> Element {
    rsx! {
        button::components::SlButton { prefix_markup: rsx! { "icon" }, "Go" }
    }
}
