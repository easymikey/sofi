//! The leptos example of `readme.md`, checked verbatim by
//! `sofi-codegen/tests/readme.rs`; `just check-leptos` compiles it.

use crate::shoelace;

use leptos::prelude::*;
use shoelace::{SlButtonVariant, components::SlButton};

/// A save button that turns red on focus.
#[component]
pub fn Save() -> impl IntoView {
    let (variant, set_variant) = signal(SlButtonVariant::Primary);
    view! {
        <SlButton
            variant=variant
            on_sl_focus=move |_event: web_sys::CustomEvent| set_variant.set(SlButtonVariant::Danger)
            prefix=|| view! { <b>"+"</b> }
        >
            "Save"
        </SlButton>
    }
}
