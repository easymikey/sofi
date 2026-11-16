//! Shared fixture generation for the dioxus tests, through
//! `sofi::dioxus::Elements`.
#![cfg(test)]

/// The fixture `name` (without `.json`) as the dioxus backend describes it; the
/// generated header names this path.
pub(crate) fn core_fixture(name: &str) -> sofi::dioxus::Elements {
    sofi::dioxus::Elements::new(format!("tests/fixtures/{name}.json"))
}

/// The dioxus-backend code for `elements`, else the error text.
pub(crate) fn code(elements: &sofi::dioxus::Elements) -> String {
    elements
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|errors| errors.to_string())
}
