//! Enum values stay raw; only the HTML `Display` path escapes them, so the
//! client backends hand the DOM unescaped text.

const MANIFEST: &str = r#"{
  "schemaVersion": "1.0.0",
  "modules": [{
    "kind": "javascript-module",
    "path": "x.js",
    "declarations": [{
      "kind": "class",
      "name": "XA",
      "customElement": true,
      "tagName": "x-a",
      "attributes": [
        { "name": "mode", "type": { "text": "'a&<>\"b' | 'c'" } },
        { "name": "loose", "type": { "text": "'a&<>\"b' | string" } },
        { "name": "count", "type": { "text": "number" } }
      ]
    }]
  }]
}"#;

fn generate(backend: sofi_core::Backend) -> String {
    let options = sofi_core::Options {
        backend,
        ..sofi_core::Options::default()
    };
    sofi_core::generate_with(MANIFEST, "x.json", &options)
        .map_or_else(|error| error.to_string(), |generated| generated.code)
}

#[test]
fn literal_enums_keep_raw_values() {
    let code = generate(sofi_core::Backend::Core);
    assert!(code.contains(r#"Self::AB => "a&<>\"b""#), "{code}");
    assert!(!code.contains("a&amp;"), "{code}");
    assert!(code.contains("write_escaped(f, value.as_str())"), "{code}");
    assert!(
        code.contains("write_escaped(f, &value.to_string())"),
        "{code}"
    );
}

#[test]
fn client_backends_pass_raw_values() {
    for backend in [sofi_core::Backend::Leptos, sofi_core::Backend::Dioxus] {
        let code = generate(backend);
        assert!(!code.contains("a&amp;"), "{code}");
    }
}
