#[cfg(test)]
mod tests {
    use sofi_compile_tests::for_maud::properties::XProps;
    use sofi_test_common::fixture;

    #[test]
    fn generated_code_snapshot() {
        let fresh = crate::support::code(&sofi::maud::Elements::new("fixtures/properties.json"));
        insta::assert_snapshot!("properties", fresh);
    }

    #[test]
    fn renders_attributes_only() {
        let element = XProps::new().anchor("a").target("t").label("l");
        assert_eq!(
            element.to_string(),
            "<x-props anchor=\"a\" target=\"t\" label=\"l\"></x-props>"
        );
    }

    #[rstest::rstest]
    #[case::protected_excluded(("protected", None, "string"), &[], &["pub fn val "])]
    #[case::quote_parity_function(("public", None, r#""a'b" | function"#), &[], &["pub fn val "])]
    #[case::conditional_reflected_enum(
        ("public", Some("val"), "NonNull<'a' | 'b' | null>"),
        &["pub enum NonNullAbNull", "Self :: A => \"a\""],
        &[],
    )]
    fn property_and_privacy_generation(
        #[case] (privacy, attribute, ty): (&str, Option<&str>, &str),
        #[case] must_contain: &[&str],
        #[case] must_not_contain: &[&str],
    ) {
        let dir = tempfile::tempdir().unwrap();
        fixture::write(
            dir.path().join("x.d.ts"),
            "export type NonNull<T> = T extends null ? never : T;\n",
        )
        .unwrap();
        let member = match attribute {
            Some(attr) => serde_json::json!({
                "kind": "field", "name": "val", "attribute": attr,
                "privacy": privacy, "type": {"text": ty}
            }),
            None => serde_json::json!({
                "kind": "field", "name": "val",
                "privacy": privacy, "type": {"text": ty}
            }),
        };
        let manifest = serde_json::json!({"modules":[{"path":"x.js","declarations":[{
            "name":"X","customElement":true,"tagName":"x-p","members":[member]
        }]}]});
        let manifest_path = dir.path().join("custom-elements.json");
        fixture::write(&manifest_path, manifest.to_string()).unwrap();
        let generated = sofi::maud::Elements::new(&manifest_path).generate().unwrap().to_string();
        assert!(
            must_contain.iter().all(|needle| generated.contains(needle)),
            "missing fragment from {must_contain:?} in:\n{generated}"
        );
        assert!(
            must_not_contain.iter().all(|needle| !generated.contains(needle)),
            "unexpected fragment from {must_not_contain:?} in:\n{generated}"
        );
    }
}
