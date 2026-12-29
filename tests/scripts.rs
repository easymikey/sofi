const SHOELACE: &str = "fixtures/scripts/shoelace/custom-elements.json";
const DIALOG_JS: &str = "@shoelace-style/shoelace/dist/components/dialog/dialog.js";
const ICON_BUTTON_JS: &str = "@shoelace-style/shoelace/dist/components/icon-button/icon-button.js";
const ICON_JS: &str = "@shoelace-style/shoelace/dist/components/icon/icon.js";

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi::{Diagnostic, maud::Elements};

    use crate::{
        scripts::{DIALOG_JS, ICON_BUTTON_JS, ICON_JS, SHOELACE},
        support::parsed,
    };

    #[rstest]
    #[case::dialog(Elements::new(SHOELACE), "sl-dialog", &[DIALOG_JS, ICON_JS, ICON_BUTTON_JS])]
    #[case::icon_button(Elements::new(SHOELACE), "sl-icon-button", &[ICON_BUTTON_JS, ICON_JS])]
    #[case::webawesome(
        Elements::new("fixtures/scripts/webawesome/custom-elements.json"),
        "wa-dialog",
        &[
            "@awesome.me/webawesome/dist/components/dialog/dialog.js",
            "@awesome.me/webawesome/dist/components/button/button.js",
            "@awesome.me/webawesome/dist/components/icon/icon.js",
            "@awesome.me/webawesome/dist/components/spinner/spinner.js",
        ],
    )]
    #[case::material_exports(
        Elements::new("fixtures/scripts/material/custom-elements.json"),
        "md-dialog", &["@material/web/dialog/dialog.js"],
    )]
    fn bundle_entries_include_transitive_registration_modules(
        #[case] library: Elements,
        #[case] selected: &str,
        #[case] expected: &[&str],
    ) {
        let modules = library.only(parsed([selected])).selected_module_specifiers().unwrap();
        assert_eq!(modules, expected);
    }

    #[rstest]
    #[case::unknown(
        "fixtures/unknown-dependency.json",
        Diagnostic::UnknownDependency {
            tag: "x-a".parse().unwrap(),
            dependency: "x-missing".parse().unwrap()
        }
    )]
    #[case::invalid(
        "fixtures/invalid-dependency.json",
        Diagnostic::InvalidDependency {
            tag: "x-a".parse().unwrap(),
            dependency: "Not A Tag".to_owned()
        }
    )]
    #[test]
    fn a_bad_dependency_is_a_diagnostic(#[case] manifest: &str, #[case] expected: Diagnostic) {
        let diagnostics: Vec<Diagnostic> =
            Elements::new(manifest).generate().unwrap().diagnostics().cloned().collect();
        assert_eq!(diagnostics, [expected]);
    }
}
