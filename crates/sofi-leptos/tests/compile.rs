//! Compiles the checked-in leptos-backend files under `tests/generated/`;
//! `just check-leptos` builds it.
#[expect(
    missing_docs,
    clippy::allow_attributes,
    clippy::must_use_candidate,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/button.rs"]
pub mod button;
#[expect(
    missing_docs,
    clippy::allow_attributes,
    clippy::must_use_candidate,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/button_acme.rs"]
pub mod button_acme;
#[expect(
    missing_docs,
    clippy::allow_attributes,
    clippy::must_use_candidate,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/clash.rs"]
pub mod clash;
#[expect(
    missing_docs,
    clippy::allow_attributes,
    clippy::must_use_candidate,
    clippy::same_name_method,
    clippy::shadow_unrelated,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/details.rs"]
pub mod details;
#[expect(
    missing_docs,
    clippy::allow_attributes,
    clippy::must_use_candidate,
    clippy::same_name_method,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/raw.rs"]
pub mod raw;
#[expect(
    missing_docs,
    clippy::allow_attributes,
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::must_use_candidate,
    clippy::same_name_method,
    clippy::shadow_unrelated,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/shoelace.rs"]
pub mod shoelace;
#[expect(
    missing_docs,
    clippy::allow_attributes,
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::must_use_candidate,
    clippy::same_name_method,
    clippy::shadow_unrelated,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "generated code is not yet held to the workspace lints"
)]
#[path = "generated/shoelace_split/mod.rs"]
pub mod shoelace_split;

/// The readme example.
#[expect(
    clippy::must_use_candidate,
    clippy::same_name_method,
    reason = "`#[component]` drops `#[must_use]` and its props derive adds an inherent `builder` beside the trait one derive adds an inherent `builder` beside the trait one"
)]
#[rustfmt::skip] // keeps the example verbatim with the readme
#[path = "compile/readme.rs"] pub mod readme;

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
            prefix=|| view! { <b>"+"</b> }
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
