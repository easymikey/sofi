//! Shared fixture generation for the maud tests, through
//! `sofi_maud::Elements`.

/// The sofi-core fixture `name` (without `.json`) as the maud port
/// describes it; the generated header names this path.
pub(crate) fn core_fixture(name: &str) -> sofi_maud::Elements {
    sofi_maud::Elements::new(format!("../sofi-core/tests/fixtures/{name}.json"))
}

/// The maud-backend code for `elements`, else the error text.
pub(crate) fn code(elements: &sofi_maud::Elements) -> String {
    elements.generate().map_or_else(
        |errors| errors.to_string(),
        |generated| generated.to_string(),
    )
}

/// The maud-backend code for the sofi-core fixture `name`, with the header
/// naming it as `just regen` does from the sofi-core directory.
pub(crate) fn fixture_code(name: &str) -> String {
    code(&core_fixture(name)).replacen(
        "from ../sofi-core/tests/fixtures/",
        "from tests/fixtures/",
        1,
    )
}
