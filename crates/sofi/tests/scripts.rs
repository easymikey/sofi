//! Import specifiers and script registration from real manifests, observed
//! through the generated `Tag`, `module_imports` and `script_tags`.

use generated::{
    scripts_acme, scripts_dialog, scripts_material, scripts_shoelace, scripts_webawesome,
};
use sofi::{Diagnostic, html::Elements};

use sofi_compile_tests::for_html as generated;

const SHOELACE: &str = "tests/fixtures/scripts/shoelace/custom-elements.json";
const DIALOG_JS: &str = "@shoelace-style/shoelace/dist/components/dialog/dialog.js";
const ICON_BUTTON_JS: &str = "@shoelace-style/shoelace/dist/components/icon-button/icon-button.js";
const ICON_JS: &str = "@shoelace-style/shoelace/dist/components/icon/icon.js";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_modules_snapshot() {
        insta::assert_snapshot!(
            "shoelace",
            Elements::new(SHOELACE).generate().unwrap().to_string()
        );
        insta::assert_snapshot!(
            "acme",
            Elements::new(SHOELACE).rename("sl-*", "acme-*").generate().unwrap().to_string()
        );
        insta::assert_snapshot!(
            "webawesome",
            Elements::new("tests/fixtures/scripts/webawesome/custom-elements.json")
                .generate()
                .unwrap()
                .to_string()
        );
        insta::assert_snapshot!(
            "material",
            Elements::new("tests/fixtures/scripts/material/custom-elements.json")
                .generate()
                .unwrap()
                .to_string()
        );
    }

    /// `compile_fail.md` includes this file, so it stays checked in; see
    /// `tests/fixtures/README.md` to refresh it.
    #[test]
    fn checked_in_dialog_module_is_current() {
        assert!(
            Elements::new(SHOELACE).only(["sl-dialog"]).generate().unwrap().to_string()
                == include_str!("generated/scripts_dialog.rs"),
            "generated/scripts_dialog.rs is stale"
        );
    }

    #[test]
    fn shoelace_dialog_pulls_in_icon_button() {
        use scripts_shoelace::{SlDialog, Tag, module_imports, script_tags};
        assert_eq!(Tag::SlDialog.name(), "sl-dialog");
        assert_eq!(SlDialog::MODULE, DIALOG_JS);
        assert_eq!(SlDialog::DEPENDENCIES, ["sl-icon-button"]);
        assert_eq!(module_imports(&[Tag::SlDialog]), [DIALOG_JS, ICON_BUTTON_JS, ICON_JS]);
        assert_eq!(
            script_tags(&[Tag::SlDialog]),
            format!(
                r#"<script type="module">import "{DIALOG_JS}";</script><script type="module">import "{ICON_BUTTON_JS}";</script><script type="module">import "{ICON_JS}";</script>"#
            )
        );
    }

    #[test]
    fn webawesome_uses_the_definition_export() {
        use scripts_webawesome::{Tag, module_imports};
        assert_eq!(Tag::WaDialog.name(), "wa-dialog");
        assert_eq!(
            module_imports(&[Tag::WaDialog]),
            [
                "@awesome.me/webawesome/dist/components/dialog/dialog.js",
                "@awesome.me/webawesome/dist/components/button/button.js",
                "@awesome.me/webawesome/dist/components/icon/icon.js",
                "@awesome.me/webawesome/dist/components/spinner/spinner.js",
            ]
        );
    }

    #[test]
    fn material_web_maps_through_exports() {
        use scripts_material::{Tag, module_imports};
        assert_eq!(Tag::MdDialog.name(), "md-dialog");
        assert_eq!(module_imports(&[Tag::MdDialog]), ["@material/web/dialog/dialog.js"]);
    }

    #[test]
    fn filtered_out_dependencies_keep_their_modules() {
        use scripts_dialog::{Tag, module_imports};
        assert_eq!(module_imports(&[Tag::SlDialog]), [DIALOG_JS, ICON_BUTTON_JS, ICON_JS]);
        assert_eq!(module_imports(&[Tag::SlIconButton]), [ICON_BUTTON_JS, ICON_JS]);
    }

    #[test]
    fn tag_enum_names_each_script_tag() {
        use scripts_shoelace::{Tag, module_imports};
        assert_eq!(Tag::SlIconButton.name(), "sl-icon-button");
        assert_eq!(Tag::SlIcon.name(), "sl-icon");
        assert_eq!(module_imports(&[Tag::SlIcon]), [ICON_JS]);
    }

    #[test]
    fn tag_enum_includes_filtered_out_dependencies() {
        use scripts_dialog::{Tag, module_imports};
        assert_eq!(Tag::SlIcon.name(), "sl-icon");
        assert_eq!(module_imports(&[Tag::SlIcon]), [ICON_JS]);
    }

    #[test]
    fn tag_enum_names_the_renamed_tag() {
        use scripts_acme::{Tag, module_imports};
        assert_eq!(Tag::SlDialog.name(), "acme-dialog");
        assert_eq!(Tag::SlIconButton.name(), "acme-icon-button");
        assert_eq!(module_imports(&[Tag::SlDialog]), [DIALOG_JS, ICON_BUTTON_JS, ICON_JS]);
    }

    #[test]
    fn unknown_dependency_is_a_diagnostic() {
        let diagnostics: Vec<Diagnostic> = Elements::new("tests/fixtures/unknown-dependency.json")
            .generate()
            .unwrap()
            .diagnostics()
            .cloned()
            .collect();
        assert_eq!(
            diagnostics,
            [Diagnostic::UnknownDependency {
                tag: "x-a".parse().unwrap(),
                dependency: "x-missing".parse().unwrap()
            }]
        );
    }

    #[test]
    fn invalid_dependency_is_a_diagnostic() {
        let diagnostics: Vec<Diagnostic> = Elements::new("tests/fixtures/invalid-dependency.json")
            .generate()
            .unwrap()
            .diagnostics()
            .cloned()
            .collect();
        assert_eq!(
            diagnostics,
            [Diagnostic::InvalidDependency {
                tag: "x-a".parse().unwrap(),
                dependency: "Not A Tag".to_owned()
            }]
        );
    }
}
