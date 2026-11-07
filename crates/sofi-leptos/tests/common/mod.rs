//! Shared fixture reading for the leptos tests.

/// The sofi-core fixture `name` (without `.json`), else the read error text.
pub(crate) fn fixture_json(name: &str) -> String {
    let path = format!(
        "{}/../sofi-core/tests/fixtures/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap_or_else(|error| error.to_string())
}

/// The leptos-backend code for the fixture `name`, else the error text.
pub(crate) fn fixture_code(name: &str) -> String {
    fixture_code_with(
        name,
        &sofi_core::Options {
            backend: &sofi_leptos::LeptosBackend,
            ..sofi_core::Options::default()
        },
    )
}

/// The code for the fixture `name` under `options`, else the error text.
pub(crate) fn fixture_code_with(
    name: &str,
    options: &sofi_core::Options<'_>,
) -> String {
    sofi_core::generate_with(
        &fixture_json(name),
        &format!("tests/fixtures/{name}.json"),
        options,
    )
    .map_or_else(|error| error.to_string(), |generated| generated.code)
}
