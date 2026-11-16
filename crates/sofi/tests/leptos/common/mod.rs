//! Shared fixture generation for the leptos tests, through
//! `sofi::leptos::Elements`.

/// The fixture `name` (without `.json`) as the leptos backend describes it; the generated header names this path.
pub(crate) fn core_fixture(name: &str) -> sofi::leptos::Elements {
    sofi::leptos::Elements::new(format!("tests/fixtures/{name}.json"))
}

/// The leptos-backend code for `elements`, else the error text.
pub(crate) fn code(elements: &sofi::leptos::Elements) -> String {
    elements
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|errors| errors.to_string())
}
