#[cfg(test)]
mod tests {
    use rstest::rstest;

    #[test]
    fn documents_sections_and_deprecations() {
        let code =
            crate::support::code(&sofi::html::Elements::new("fixtures/docs.json").meta(true));
        let missing: Vec<&str> = [
            "/// Short.\n///\n/// Long.\n///\n/// # Slots\n///\n/// - `icon`: An icon.\n",
            "/// # Events\n///\n/// - `x-go`: Goes.\n",
            "/// # CSS custom properties\n///\n/// - `--x-gap`: Gap.\n",
            "/// # CSS parts\n///\n/// - `base`: Base.\n",
            "/// # Methods\n///\n/// - `focus`: Focuses.\n#[deprecated(note = \"Use x-new.\")]\n",
            "#[deprecated]\n    pub fn size(self, size: impl OptStr) -> Self",
            "#[deprecated(note = \"Use x-old.\")]\n    Base,",
        ]
        .into_iter()
        .filter(|expected| !code.contains(expected))
        .collect();
        assert_eq!(missing, Vec::<&str>::new(), "missing in\n{code}");
        assert!(!code.contains("secret"));
        assert!(!code.contains("#[deprecated]\n    pub fn mode"));
    }

    /// The generated element's doc lines, as rustdoc reads them.
    fn emitted(description: &str) -> String {
        let manifest = serde_json::json!({
            "schemaVersion": "1.0.0",
            "modules": [{"kind": "javascript-module", "path": "element.js", "declarations": [{
                "kind": "class", "name": "XDoc", "customElement": true,
                "tagName": "x-doc", "description": description
            }]}]
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom-elements.json");
        std::fs::write(&path, manifest.to_string()).unwrap();
        let code = sofi::Elements::<sofi::Html>::new(path).generate().unwrap().to_string();
        let file = syn::parse_file(&code).unwrap();
        let element = file
            .items
            .iter()
            .filter_map(|item| syn::parse2::<syn::ItemStruct>(quote::quote!(#item)).ok())
            .find(|item| item.ident == "XDoc")
            .unwrap();
        element.attrs.iter().filter_map(doc_line).collect::<Vec<_>>().join("\n")
    }

    /// `/// text` for the `#[doc = "text"]` attribute.
    fn doc_line(attribute: &syn::Attribute) -> Option<String> {
        let value = &attribute.meta.require_name_value().ok()?.value;
        let text: syn::LitStr = syn::parse2(quote::quote!(#value)).ok()?;
        Some(format!("///{}", text.value()))
    }

    #[rstest]
    #[case::backtick_fence("backtick_fence", "Go.\n\n```rust\nrun();\n```\n\nDone.")]
    #[case::tilde_fence("tilde_fence", "~~~\nrun();\n~~~")]
    #[case::four_space_block("four_space_block", "Go.\n\n    run();\n\nDone.")]
    #[case::tab_block("tab_block", "Go.\n\n\trun();\n\nDone.")]
    #[case::nested_fences("nested_fences", "````\n```\nrun();\n```\n````\nafter <b>")]
    #[case::quoted_fence("quoted_fence", "> ```rust\n> run();\n> ```")]
    #[case::listed_fence("listed_fence", "- ```\n\n```rust\nrun();\n```")]
    #[case::html_block_then_fence("html_block_then_fence", "<div>\n```\n\n```rust\nrun();\n```")]
    #[case::indented_closer("indented_closer", "```\nrun();\n   ```\n```rust\nrun();\n```")]
    #[case::script("script", "<script>alert(1)</script> & more")]
    #[case::javascript_link("javascript_link", "[x](javascript:alert(1)) and [`Item`]")]
    #[case::web_link_kept(
        "web_link_kept",
        "See [docs](https://a.b/c?d=1&e=2) and [`x`](http://a.b)."
    )]
    #[case::escaped_bracket("escaped_bracket", "\\[x](y) \\<b> \\&")]
    #[case::inline_code_kept("inline_code_kept", "Use `<b>`, ``a ` [x]`` and `[x]`.")]
    #[case::unclosed_span_escapes("unclosed_span_escapes", "`<img src=x onerror=1>")]
    fn hostile_descriptions_become_inert_prose(#[case] name: &str, #[case] description: &str) {
        insta::assert_snapshot!(name, emitted(description));
    }

    #[cfg(all(feature = "maud", feature = "leptos", feature = "dioxus"))]
    #[test]
    fn no_backend_writes_a_rust_fence_from_manifest_text() {
        let fences = [
            crate::support::fixture_code::<sofi::Html>("hostile-names"),
            crate::support::fixture_code::<sofi::maud::Maud>("hostile-names"),
            crate::support::fixture_code::<sofi::leptos::Leptos>("hostile-names"),
            crate::support::fixture_code::<sofi::dioxus::Dioxus>("hostile-names"),
        ]
        .map(|code| rust_fences(&code));
        assert_eq!(fences, [0; 4]);
    }

    /// The doc lines of `code` that open a `rust` fence.
    #[cfg(all(feature = "maud", feature = "leptos", feature = "dioxus"))]
    fn rust_fences(code: &str) -> usize {
        code.lines().filter(|line| line.trim_start().starts_with("/// ```rust")).count()
    }

    #[rstest]
    #[case::descriptions("hostile-docs")]
    #[case::names("hostile-names")]
    fn manifest_text_runs_no_doctest(#[case] fixture: &str) {
        let code = crate::support::fixture_code::<sofi::Html>(fixture);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
        std::fs::write(&file, code).unwrap();
        let output = std::process::Command::new("rustdoc")
            .args(["--test", "--edition", "2024", "--crate-name", "hostile"])
            .arg(&file)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
        assert!(text.contains("running 0 tests"), "{text}");
    }
}
