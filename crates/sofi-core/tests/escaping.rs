//! Enum values stay raw; only the HTML `Display` path escapes them, so the
//! client backends hand the DOM unescaped text.

/// The generated source, or the error text so a failure shows in the assert.
fn generate() -> String {
    sofi_core::html::Elements::new("tests/fixtures/escaping.json")
        .generate()
        .map_or_else(
            |errors| errors.to_string(),
            |generated| generated.to_string(),
        )
}

#[test]
fn literal_enums_keep_raw_values() {
    let code = generate();
    assert!(code.contains(r#"Self::AB => "a&<>\"b""#), "{code}");
    assert!(!code.contains("a&amp;"), "{code}");
    assert!(code.contains("write_escaped(f, value.as_str())"), "{code}");
    assert!(
        code.contains("write_escaped(f, &value.to_string())"),
        "{code}"
    );
}
