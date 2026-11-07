//! Shared fixture reading for the maud tests.

/// The sofi-core fixture `name` (without `.json`), else the read error text.
pub(crate) fn fixture_json(name: &str) -> String {
    let path = format!(
        "{}/../sofi-core/tests/fixtures/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap_or_else(|error| error.to_string())
}

/// The maud-backend code for the fixture `name`, else the error text.
pub(crate) fn fixture_code(name: &str) -> String {
    let options = sofi_core::Options {
        backend: &sofi_maud::MaudBackend,
        ..sofi_core::Options::default()
    };
    sofi_core::generate_with(
        &fixture_json(name),
        &format!("tests/fixtures/{name}.json"),
        &options,
    )
    .map_or_else(|error| error.to_string(), |generated| generated.code)
}
