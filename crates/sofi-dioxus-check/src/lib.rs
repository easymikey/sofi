//! Compiles the Dioxus-backend files checked in under
//! `crates/sofi-core/tests/generated/dioxus/`.

#[path = "../../sofi-core/tests/generated/dioxus/details.rs"]
pub mod details;
#[path = "../../sofi-core/tests/generated/dioxus/button.rs"]
pub mod button;
#[path = "../../sofi-core/tests/generated/dioxus/button_acme.rs"]
pub mod button_acme;
#[path = "../../sofi-core/tests/generated/dioxus/shoelace.rs"]
pub mod shoelace;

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
#[component]
pub fn PropertyExample(invalid: bool) -> Element {
    rsx! {
        shoelace::components::SlButton { invalid, "Go" }
    }
}
