//! Compiles the checked-in leptos-backend files of `sofi-core`.

#[expect(clippy::must_use_candidate, reason = "`#[component]` wraps the function")]
#[rustfmt::skip]
#[path = "../../sofi-core/tests/generated/leptos/details.rs"]
pub mod details;
#[expect(clippy::must_use_candidate, reason = "`#[component]` wraps the function")]
#[rustfmt::skip]
#[path = "../../sofi-core/tests/generated/leptos/button.rs"] pub mod button;
#[expect(clippy::must_use_candidate, reason = "`#[component]` wraps the function")]
#[rustfmt::skip]
#[path = "../../sofi-core/tests/generated/leptos/button_acme.rs"] pub mod button_acme;
#[expect(
    clippy::doc_markdown,
    clippy::must_use_candidate,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
#[rustfmt::skip]
#[path = "../../sofi-core/tests/generated/leptos/shoelace.rs"]
pub mod shoelace;

#[expect(clippy::must_use_candidate, reason = "`#[component]` wraps the function")]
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
            prefix=|| view! { <b>"+"</b> }
        >
            "Save"
        </SlButton>
        <SlAlert base=base open=true />
    }
}
