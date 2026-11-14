//! The checked-in files sofi generates for the leptos backend, compiled under looser lints.

#[rustfmt::skip]
#[path = "../../sofi-leptos/tests/generated/button.rs"]
pub mod button;
#[rustfmt::skip]
#[path = "../../sofi-leptos/tests/generated/button_acme.rs"]
pub mod button_acme;
#[rustfmt::skip]
#[path = "../../sofi-leptos/tests/generated/clash.rs"]
pub mod clash;
#[rustfmt::skip]
#[path = "../../sofi-leptos/tests/generated/details.rs"]
pub mod details;
#[rustfmt::skip]
#[path = "../../sofi-leptos/tests/generated/plain.rs"]
pub mod plain;
#[rustfmt::skip]
#[path = "../../sofi-leptos/tests/generated/raw.rs"]
pub mod raw;
#[rustfmt::skip]
#[path = "../../sofi-leptos/tests/generated/shoelace.rs"]
pub mod shoelace;
#[rustfmt::skip]
#[path = "../../sofi-leptos/tests/generated/shoelace_split/mod.rs"]
pub mod shoelace_split;

/// The readme example.
#[rustfmt::skip] // keeps the example verbatim with the readme
pub mod readme;

use leptos::prelude::*;
use shoelace::{
    SlButtonVariant,
    components::{SlAlert, SlButton},
};

/// The props take plain values, signals, callbacks and children.
#[must_use]
pub fn demo() -> impl IntoView {
    let (variant, set_variant) = signal(SlButtonVariant::Primary);
    let base = Signal::stored_local(wasm_bindgen::JsValue::NULL);
    view! {
        <SlButton
            variant=variant
            disabled=true
            title="Save"
            on_sl_focus=move |_event: web_sys::CustomEvent| set_variant.set(SlButtonVariant::Danger)
            prefix=|| view! { <SlButton attr:slot="prefix">"+"</SlButton> }
            suffix_markup=|| view! { <b>"+"</b> }
        >
            "Save"
        </SlButton>
        <SlAlert base=base open=true />
    }
}

/// The modules layout: the component is in `mod.rs`, its variant type in the
/// element file.
#[must_use]
pub fn modules_demo() -> impl IntoView {
    view! {
        <shoelace_split::components::SlButton variant=shoelace_split::SlButtonVariant::Primary>
            "Save"
        </shoelace_split::components::SlButton>
    }
}

/// `x-a` has a `key` attribute and `x-a-props` the component `XAProps2`
/// beside the `XAProps` that `#[component]` makes for `XA`.
#[must_use]
pub fn clash_demo() -> impl IntoView {
    view! {
        <clash::components::XA key="k" />
        <clash::components::XAProps2 />
    }
}

/// A literal union with characters HTML would escape.
#[test]
fn passes_raw_values() {
    assert_eq!(raw::XAMode::AB.as_str(), "a&<>\"b");
}

#[test]
fn an_element_in_a_slot_carries_the_slot_itself() {
    use button::Slottable;
    let icon = button::SlButton::default();
    let button = button::SlButton { prefix: Some(icon.in_slot("prefix")), ..Default::default() };
    assert_eq!(
        button.to_string(),
        r#"<sl-button><sl-button slot="prefix"></sl-button></sl-button>"#
    );

    let button = button::SlButton {
        prefix: Some(button::Slotted::Markup("+".into())),
        ..Default::default()
    };
    assert_eq!(
        button.to_string(),
        r#"<sl-button><span slot="prefix" style="display:contents">+</span></sl-button>"#
    );
}
