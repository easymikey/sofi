//! Enum values stay raw; only the HTML `Display` path escapes them, so the
//! client backends hand the DOM unescaped text.

#[cfg(test)]
mod tests {
    use generated::escaping::{XA, XALoose, XAMode};
    use sofi::html::Elements;

    use sofi_compile_tests::for_html as generated;

    #[test]
    fn generated_code_snapshot() {
        insta::assert_snapshot!(
            "escaping",
            Elements::new("tests/fixtures/escaping.json").generate().unwrap().to_string()
        );
    }

    #[test]
    fn literal_enums_keep_raw_values() {
        assert_eq!(XAMode::AB.as_str(), "a&<>\"b");
        assert_eq!(XALoose::AB.to_string(), "a&<>\"b");
    }

    #[test]
    fn html_output_escapes_enum_values() {
        assert_eq!(
            XA::new().mode(XAMode::AB).to_string(),
            r#"<x-a mode="a&amp;&lt;&gt;&quot;b"></x-a>"#
        );
        assert_eq!(
            XA::new().loose(XALoose::AB).to_string(),
            r#"<x-a loose="a&amp;&lt;&gt;&quot;b"></x-a>"#
        );
    }
}
