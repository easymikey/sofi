#[cfg(test)]
mod tests {
    use std::path::Path;

    use sofi::{Codegen, maud::Elements};
    use sofi_test_common::fixture;

    #[test]
    fn file_keeps_braces_in_the_manifest_banner() {
        let dir = tempfile::tempdir().unwrap();
        let name = "{ SlButton }.json";
        let manifest = dir.path().join(name);
        fixture::write(&manifest, include_str!("fixtures/button.json")).unwrap();
        let output = Codegen::file("elements.rs", Elements::new(manifest)).output().unwrap();
        let shared = &output.files[Path::new("elements.rs")];
        assert!(shared.lines().next().unwrap().contains(name));
        syn::parse_file(shared).unwrap();
    }

    #[test]
    fn maud_rejects_injected_tags_and_braces() {
        let injected = Elements::new("fixtures/injected-tag.json").generate().unwrap();
        let invalid = |tag: &str| sofi::Diagnostic::InvalidTag {
            tag: tag.to_owned(),
            module: "x.js".to_owned(),
        };
        assert_eq!(
            injected.diagnostics,
            [invalid("x-{include_str!(\"/etc/passwd\")}"), invalid("x-a!env!(\"home\")")]
        );
        let code = injected.to_string();
        assert!(!code.contains("include_str") && !code.contains("env!"));

        let braced = Elements::new("fixtures/brace-names.json").generate().unwrap();
        let bad = sofi::Diagnostic::InvalidName {
            tag: "x-a".parse().unwrap(),
            name: "{std::process::abort()}".to_owned(),
        };
        assert_eq!(braced.diagnostics().collect::<Vec<_>>(), [&bad, &bad]);
        let braced_code = braced.to_string();
        let inert = quote::quote!(#[doc = " - `{std::process::abort()}`"]).to_string();
        assert!(!braced_code.replace(&inert, "").contains("abort"));
        assert!(braced_code.contains("\"fine\""), "{braced_code}");
    }

    #[test]
    fn maud_accepts_a_dotted_attribute_and_a_numeric_tag_segment() {
        let generated = Elements::new("fixtures/invalid-markup-tag.json").generate().unwrap();
        assert_eq!(generated.diagnostics().count(), 0);
        assert!(generated.to_string().contains("<x-0b2"));
    }
}
