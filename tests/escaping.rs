#[cfg(test)]
mod tests {
    use generated::escaping::{XA, XALoose, XAMode};
    use sofi::html::Elements;

    use sofi_compile_tests::for_html as generated;

    #[test]
    fn generated_code_snapshot() {
        insta::assert_snapshot!(
            "escaping",
            Elements::new("fixtures/escaping.json").generate().unwrap().to_string()
        );
    }

    #[rstest::rstest]
    #[case::quotes_and_ampersand(
        r#"a" onclick="alert(1)&b"#,
        "a&quot; onclick=&quot;alert(1)&amp;b"
    )]
    #[case::angle_brackets_and_entity("é<>&lt;", "é&lt;&gt;&amp;lt;")]
    fn slot_html_escapes_attribute_value(#[case] slot: &str, #[case] escaped: &str) {
        use generated::button::{SlButton, Slottable};

        let plain = SlButton::new().to_string();
        let (start, rest) = plain.split_at_checked(SlButton::OPEN).unwrap();
        assert_eq!(SlButton::new().slot_html(slot), format!(r#"{start} slot="{escaped}"{rest}"#));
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

    #[test]
    fn literal_enums_parse_with_from_str_and_format_with_display() {
        let parsed: XAMode = "a&<>\"b".parse().unwrap();
        assert_eq!(parsed, XAMode::AB);
        assert_eq!(parsed.to_string(), "a&<>\"b");

        let custom: XAMode = "future-mode".parse().unwrap();
        assert_eq!(custom.as_str(), "future-mode");
        assert_eq!(custom.to_string(), "future-mode");
    }

    #[test]
    fn open_union_streams_and_escapes_known_and_dynamic_values() {
        assert_eq!(
            XA::new().loose(XALoose::String("1<2 & '3'".to_owned())).to_string(),
            r#"<x-a loose="1&lt;2 &amp; &#39;3&#39;"></x-a>"#,
        );
    }
}
