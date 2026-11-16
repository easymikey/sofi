//! Shared fixture generation for the maud tests, through
//! `sofi::maud::Elements`.

/// The fixture `name` (without `.json`) as the maud backend describes it; the generated header names this path.
pub(crate) fn core_fixture(name: &str) -> sofi::maud::Elements {
    sofi::maud::Elements::new(format!("tests/fixtures/{name}.json"))
}

/// The maud-backend code for `elements`, else the error text.
pub(crate) fn code(elements: &sofi::maud::Elements) -> String {
    elements
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|errors| errors.to_string())
}

/// The maud-backend code for the fixture `name`.
pub(crate) fn fixture_code(name: &str) -> String {
    code(&core_fixture(name))
}
