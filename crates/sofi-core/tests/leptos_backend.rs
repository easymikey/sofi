//! The leptos backend: checked-in files are current. `sofi-leptos-check`
//! compiles them against `leptos`.

/// Fixture source path, fixture JSON, checked-in leptos-backend file.
const FIXTURES: [(&str, &str, &str); 3] = [
    (
        "tests/fixtures/details.json",
        include_str!("fixtures/details.json"),
        include_str!("generated/leptos/details.rs"),
    ),
    (
        "tests/fixtures/button.json",
        include_str!("fixtures/button.json"),
        include_str!("generated/leptos/button.rs"),
    ),
    (
        "tests/fixtures/shoelace-2.20.1.json",
        include_str!("fixtures/shoelace-2.20.1.json"),
        include_str!("generated/leptos/shoelace.rs"),
    ),
];

#[test]
fn checked_in_files_are_current() {
    let options = sofi_core::Options {
        backend: sofi_core::Backend::Leptos,
        ..sofi_core::Options::default()
    };
    for (source, json, checked_in) in FIXTURES {
        let fresh = sofi_core::generate_with(json, source, &options)
            .map_or_else(|error| error.to_string(), |generated| generated.code);
        assert!(fresh == checked_in, "{source}: generated file is stale");
    }
}
