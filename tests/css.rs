#[cfg(test)]
mod tests {
    use sofi_compile_tests::for_html::css;
    use sofi_test_common::fixture;

    use css::{CssProperty, Part, Slot, State, XCss, XCssCssProperty, XCssPart, XCssState};

    #[test]
    fn generated_code_snapshot() {
        let fresh =
            crate::support::code(&sofi::html::Elements::new("fixtures/css.json").meta(true));
        insta::assert_snapshot!("css", fresh);
    }

    #[test]
    fn lists_own_then_inherited_names() {
        let slot = |name, description| Slot { name, description };
        assert_eq!(
            XCss::SLOTS,
            &[
                slot("", "Content."),
                slot("prefix", "Own prefix."),
                slot("suffix", "Inherited suffix."),
            ]
        );
        let part = |name, description| Part { name, description };
        assert_eq!(
            XCss::PARTS,
            &[
                part("base", "Own base."),
                part("label", ""),
                part("base-wrapper", "Inherited wrapper."),
            ]
        );
        assert_eq!(
            XCss::CSS_PROPERTIES,
            &[
                CssProperty {
                    name: "--border-radius",
                    description: "Corner radius.",
                    syntax: None,
                    default: None,
                },
                CssProperty {
                    name: "--sl-input-height-small",
                    description: "Inherited height.",
                    syntax: Some("<length>"),
                    default: Some("1.875rem"),
                },
            ]
        );
        assert_eq!(
            XCss::STATES,
            &[
                State { name: "checked", description: "When checked." },
                State { name: "loading", description: "" },
            ]
        );
        assert_eq!(XCssPart::BaseWrapper.as_str(), "base-wrapper");
        assert_eq!(XCssCssProperty::BorderRadius.as_str(), "--border-radius");
        assert_eq!(XCssCssProperty::SlInputHeightSmall.as_str(), "--sl-input-height-small");
        assert_eq!(XCssState::Loading.as_str(), "loading");
    }

    #[test]
    fn style_drops_a_value_escaping_the_declaration_separator() {
        let style = css::XCssStyle::new().border_radius("red\\").sl_input_height_small("8px");
        assert_eq!(style.to_string(), "--sl-input-height-small: 8px;");
    }

    #[test]
    fn state_selector() {
        assert_eq!(XCssState::Loading.selector("x-css"), "x-css:state(loading)");
    }

    #[test]
    fn feature_collision_diagnostic_names_the_shared_tokens_module() {
        let dir = tempfile::tempdir().unwrap();
        let css = dir.path().join("theme.css");
        fixture::write(&css, ":root { --a: 1px; }").unwrap();
        // Both the CSS constant and the stripped x-a element are named A.
        let elements = sofi::html::Elements::new("fixtures/dependent.json")
            .strip_prefix("x-")
            .tokens_from(css);
        let errors = sofi::Codegen::features("elements", elements).output().unwrap_err();
        assert!(
            errors.to_string().contains("cannot put elements behind features as tokens names them"),
            "{errors}"
        );
    }

    #[test]
    fn tokens_from_scans_css_custom_properties_and_tracks_input() {
        let dir = tempfile::tempdir().unwrap();
        let css_path = dir.path().join("theme.css");
        fixture::write(
            &css_path,
            "/* --sl-ignored-comment: 1px; */\n\
             :root {\n\
               --sl-color-primary: #0ea5e9;\n\
               --sl-spacing-x-large: 2rem;\n\
               --brand-surface: #fff;\n\
             }\n\
             .card { content: '; --quoted: 0;'; color: var(--reference-only); }\n",
        )
        .unwrap();
        let output = sofi::Codegen::file(
            "bare.rs",
            sofi::html::Elements::new("fixtures/bare.json")
                .strip_prefix("sl-")
                .tokens_from(&css_path),
        )
        .output()
        .unwrap();
        let code = output.files.values().next().unwrap();
        assert!(code.contains("pub mod tokens {"), "{code}");
        assert!(code.contains(r#"pub const COLOR_PRIMARY: &str = "var(--sl-color-primary)";"#));
        assert!(code.contains(r#"pub const SPACING_X_LARGE: &str = "var(--sl-spacing-x-large)";"#));
        assert!(code.contains(r#"pub const BRAND_SURFACE: &str = "var(--brand-surface)";"#));
        assert!(
            ["IGNORED_COMMENT", "QUOTED", "REFERENCE_ONLY"].iter().all(|word| !code.contains(word)),
            "{code}"
        );
        assert!(output.inputs.contains(&sofi::Input::Project { path: css_path }));
    }
}
