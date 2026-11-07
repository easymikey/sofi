//! The dioxus backend: checked-in files are current. `just check-dioxus`
//! compiles them against `dioxus`.

/// Fixture source path, fixture JSON, checked-in dioxus-backend file.
const FIXTURES: [(&str, &str, &str); 3] = [
    (
        "tests/fixtures/details.json",
        include_str!("fixtures/details.json"),
        include_str!("generated/dioxus/details.rs"),
    ),
    (
        "tests/fixtures/button.json",
        include_str!("fixtures/button.json"),
        include_str!("generated/dioxus/button.rs"),
    ),
    (
        "tests/fixtures/shoelace-2.20.1.json",
        include_str!("fixtures/shoelace-2.20.1.json"),
        include_str!("generated/dioxus/shoelace.rs"),
    ),
];

#[test]
fn checked_in_files_are_current() {
    let options = sofi_core::Options {
        backend: sofi_core::Backend::Dioxus,
        ..sofi_core::Options::default()
    };
    for (source, json, checked_in) in FIXTURES {
        let fresh = sofi_core::generate_with(json, source, &options)
            .map_or_else(|error| error.to_string(), |generated| generated.code);
        assert!(fresh == checked_in, "{source}: generated file is stale");
    }
}

/// `x-a` and `x-a-props`: the component `XA` makes `XAProps`.
const CLASH: &str = r#"{"modules": [{"path": "a.js", "declarations": [
    {"name": "A", "customElement": true, "tagName": "x-a",
     "attributes": [{"name": "key", "type": {"text": "string"}}]},
    {"name": "B", "customElement": true, "tagName": "x-a-props"}
]}]}"#;

fn clash(backend: sofi_core::Backend) -> String {
    let options = sofi_core::Options {
        backend,
        ..sofi_core::Options::default()
    };
    sofi_core::generate_with(CLASH, "clash.json", &options)
        .map_or_else(|error| error.to_string(), |generated| generated.code)
}

#[test]
fn reserved_names_do_not_clash() {
    for backend in [sofi_core::Backend::Dioxus, sofi_core::Backend::Leptos] {
        let code = clash(backend);
        assert!(!code.contains("pub struct XAProps {"), "{code}");
    }
    let code = clash(sofi_core::Backend::Dioxus);
    assert!(code.contains("key_2: Option<String>"), "{code}");
    assert!(!code.contains("key: Option"), "{code}");
}

/// `x-p` with a read-write property: renders set it only when it changed.
const PROPERTY: &str = r#"{"modules": [{"path": "p.js", "declarations": [
    {"name": "P", "customElement": true, "tagName": "x-p",
     "members": [{"kind": "field", "name": "value", "type": {"text": "string"}}]}
]}]}"#;

#[test]
fn properties_are_set_only_when_changed() {
    let options = sofi_core::Options {
        backend: sofi_core::Backend::Dioxus,
        ..sofi_core::Options::default()
    };
    let code = sofi_core::generate_with(PROPERTY, "p.json", &options)
        .map_or_else(|error| error.to_string(), |generated| generated.code);
    assert!(code.contains("js_sys::Object::is(value, last)"), "{code}");
    assert!(!code.contains("use_signal"), "{code}");
}
