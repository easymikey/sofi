#[cfg(test)]
mod tests {
    use css::{XCssCssProperty, XCssPart, XCssState};
    use sofi_compile_tests::for_maud::css;
    use sofi_test_common::fixture;

    #[test]
    fn generated_code_snapshot() {
        let fresh = crate::support::code(&sofi::maud::Elements::new("fixtures/css.json"));
        insta::assert_snapshot!("css", fresh);
    }

    #[test]
    fn lists_own_then_inherited_names() {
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
    fn valid_style_overwrites_move_to_the_end() {
        let style = css::XCssStyle::new()
            .border_radius("4px")
            .sl_input_height_small("8px")
            .border_radius("6px")
            .sl_input_height_small("invalid;");
        assert_eq!(style.to_string(), "--sl-input-height-small: 8px; --border-radius: 6px;");
    }

    #[test]
    fn state_selector() {
        assert_eq!(XCssState::Loading.selector("x-css"), "x-css:state(loading)");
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
            sofi::maud::Elements::new("fixtures/bare.json")
                .strip_prefix("sl-")
                .tokens_from(&css_path),
        )
        .output()
        .unwrap();
        let code = output.files.values().next().unwrap();
        assert!(code.contains("pub mod tokens {"), "{code}");
        let constants = [
            quote::quote!(
                pub const COLOR_PRIMARY: &str = "var(--sl-color-primary)";
            ),
            quote::quote!(
                pub const SPACING_X_LARGE: &str = "var(--sl-spacing-x-large)";
            ),
            quote::quote!(
                pub const BRAND_SURFACE: &str = "var(--brand-surface)";
            ),
        ];
        assert!(constants.iter().all(|item| code.contains(&item.to_string())));
        assert!(
            ["IGNORED_COMMENT", "QUOTED", "REFERENCE_ONLY"].iter().all(|word| !code.contains(word)),
            "{code}"
        );
        assert!(output.inputs.contains(&sofi::Input::Project { path: css_path }));
    }
}
