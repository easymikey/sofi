#[cfg(feature = "dioxus")]
#[cfg(test)]
mod tests {
    use sofi::{Diagnostic, Unsupported, dioxus::Elements};

    #[test]
    fn invalid_tag_is_reported_and_invalid_name_is_not() {
        let generated = Elements::new("fixtures/invalid-markup-tag.json").generate().unwrap();
        let found: Vec<&Diagnostic> = generated.diagnostics().collect();
        assert_eq!(
            found,
            [&Diagnostic::Unsupported {
                backend: "dioxus",
                tag: "x-0b2".parse().unwrap(),
                what: Unsupported::Tag,
            }]
        );
    }
}
