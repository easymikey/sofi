use generated::{
    scripts_acme, scripts_dialog, scripts_material, scripts_shoelace, scripts_webawesome,
};
use sofi::{Diagnostic, html::Elements};

use sofi_compile_tests::for_html as generated;

const SHOELACE: &str = "fixtures/scripts/shoelace/custom-elements.json";
const DIALOG_JS: &str = "@shoelace-style/shoelace/dist/components/dialog/dialog.js";
const ICON_BUTTON_JS: &str = "@shoelace-style/shoelace/dist/components/icon-button/icon-button.js";
const ICON_JS: &str = "@shoelace-style/shoelace/dist/components/icon/icon.js";

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::support::parsed;

    #[rstest]
    #[case::shoelace("shoelace", Elements::new(SHOELACE))]
    #[case::acme("acme", Elements::new(SHOELACE).rename(parsed(["sl-*=acme-*"])))]
    #[case::webawesome(
        "webawesome",
        Elements::new("fixtures/scripts/webawesome/custom-elements.json")
    )]
    #[case::material("material", Elements::new("fixtures/scripts/material/custom-elements.json"))]
    #[case::dialog("dialog", Elements::new(SHOELACE).only(parsed(["sl-dialog"])))]
    fn generated_modules_snapshot(#[case] name: &str, #[case] elements: Elements) {
        insta::assert_snapshot!(name, elements.generate().unwrap().to_string());
    }

    #[cfg(all(feature = "maud", feature = "leptos", feature = "dioxus"))]
    fn bundled<B: sofi::Backend + Default>() -> sofi::Elements<B> {
        sofi::Elements::new("fixtures/button.json").loader(sofi::Loader::Bundle)
    }

    #[cfg(all(feature = "maud", feature = "leptos", feature = "dioxus"))]
    #[rstest]
    #[case::html(sofi::Codegen::file("elements.rs", bundled::<sofi::Html>()), "impl core::fmt::Display for SlButton {")]
    #[case::maud(sofi::Codegen::features("elements", bundled::<sofi::maud::Maud>()), "impl maud::Render for SlButton {")]
    #[case::leptos(sofi::Codegen::modules("elements", bundled::<sofi::leptos::Leptos>()), "pub fn SlButton(")]
    #[case::dioxus(sofi::Codegen::features("elements", bundled::<sofi::dioxus::Dioxus>()), "pub fn SlButton(")]
    fn bundle_keeps_rendering_and_omits_script_registration(
        #[case] plan: sofi::Codegen,
        #[case] renderer: &str,
    ) {
        let source = plan.output().unwrap().files.into_values().collect::<Vec<_>>().join("\n");
        assert!(source.contains(renderer));
        let helpers = [
            "pub const IMPORT_MAP",
            "pub const MODULE",
            "pub const DEPENDENCIES",
            "pub enum Tag {",
            "fn module_imports(",
            "fn import_map(",
            "fn script_tags(",
            "fn import_map_markup(",
            "fn script_tags_markup(",
        ];
        assert!(helpers.iter().all(|helper| !source.contains(helper)));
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
        assert_eq!(
            Tag::SlDialog.fouc_css(),
            "acme-dialog:is(:not(:defined),[defer-hydration]){visibility:hidden}"
        );
        assert_eq!(module_imports(&[Tag::SlDialog]), [DIALOG_JS, ICON_BUTTON_JS, ICON_JS]);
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
    fn a_bad_dependency_is_a_diagnostic(#[case] manifest: &str, #[case] expected: Diagnostic) {
        let diagnostics: Vec<Diagnostic> =
            Elements::new(manifest).generate().unwrap().diagnostics().cloned().collect();
        assert_eq!(diagnostics, [expected]);
    }
}
