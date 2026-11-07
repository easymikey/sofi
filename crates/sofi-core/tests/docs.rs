//! Element rustdoc sections and `#[deprecated]` from the manifest.

const MANIFEST: &str = r#"{
  "schemaVersion": "1.0.0",
  "modules": [{
    "kind": "javascript-module",
    "path": "x.js",
    "declarations": [{
      "kind": "class",
      "name": "XOld",
      "customElement": true,
      "tagName": "x-old",
      "summary": "Short.",
      "description": "Long.",
      "deprecated": "Use x-new.",
      "attributes": [
        { "name": "size", "type": { "text": "string" }, "deprecated": true },
        { "name": "mode", "type": { "text": "string" }, "deprecated": false }
      ],
      "slots": [{ "name": "icon", "description": "An icon." }],
      "events": [{ "name": "x-go", "description": "Goes." }],
      "cssProperties": [{ "name": "--x-gap", "description": "Gap." }],
      "cssParts": [
        { "name": "base", "description": "Base.", "deprecated": "Use x-old." }
      ],
      "members": [
        { "kind": "method", "name": "focus", "description": "Focuses." },
        { "kind": "method", "name": "secret", "privacy": "private" }
      ]
    }]
  }]
}"#;

#[test]
fn documents_sections_and_deprecations() {
    let code =
        sofi_core::generate_with(MANIFEST, "x.json", &sofi_core::Options::default())
            .map_or_else(|error| error.to_string(), |generated| generated.code);
    for expected in [
        "/// Short.\n///\n/// Long.\n///\n/// # Slots\n///\n/// - `icon`: An icon.\n",
        "/// # Events\n///\n/// - `x-go`: Goes.\n",
        "/// # CSS custom properties\n///\n/// - `--x-gap`: Gap.\n",
        "/// # CSS parts\n///\n/// - `base`: Base.\n",
        "/// # Methods\n///\n/// - `focus`: Focuses.\n#[deprecated(note = \"Use x-new.\")]\n",
        "#[deprecated]\n    pub size: Option<String>,",
        "#[deprecated(note = \"Use x-old.\")]\n    Base,",
    ] {
        assert!(code.contains(expected), "missing {expected:?} in\n{code}");
    }
    assert!(!code.contains("secret"));
    assert!(!code.contains("#[deprecated]\n    pub mode"));
}
