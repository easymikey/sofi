//! The Dioxus example of `readme.md`, checked verbatim by
//! `sofi-core/tests/readme.rs`.

use crate::shoelace;

use dioxus::prelude::*;

#[component]
pub fn Alert() -> Element {
    let mut shown = use_signal(|| 0);
    rsx! {
        shoelace::components::SlAlert {
            open: true,
            on_sl_show: move |_event: web_sys::CustomEvent| shown += 1,
            "Shown {shown} times"
        }
    }
}

/// A typed event detail.
pub fn shown_tab(event: &web_sys::CustomEvent) -> Option<String> {
    shoelace::SlTabGroupSlTabShowDetail::from_event(event).map(|detail| detail.name)
}
