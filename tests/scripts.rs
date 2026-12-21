use generated::{
    scripts_acme, scripts_dialog, scripts_material, scripts_shoelace, scripts_webawesome,
};
use sofi::{Diagnostic, html::Elements};
use sofi_test_common::fixture;

use sofi_compile_tests::for_html as generated;

const SHOELACE: &str = "fixtures/scripts/shoelace/custom-elements.json";
const DIALOG_JS: &str = "@shoelace-style/shoelace/dist/components/dialog/dialog.js";
const ICON_BUTTON_JS: &str = "@shoelace-style/shoelace/dist/components/icon-button/icon-button.js";
const ICON_JS: &str = "@shoelace-style/shoelace/dist/components/icon/icon.js";

type PageSender = std::sync::mpsc::Sender<(String, Vec<scripts_shoelace::Tag>)>;

// This guard runs after the inner page's reset but before the outer page's
// reset, while both renders are unwinding on the same thread.
struct OuterPage {
    output: String,
    send: PageSender,
}

impl Drop for OuterPage {
    fn drop(&mut self) {
        let tags = scripts_shoelace::current_tags();
        drop(self.send.send((std::mem::take(&mut self.output), tags)));
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::scripts::*;
    use crate::support::parsed;

    /// The full output of these libraries is snapshotted in `real.rs` and compiled by
    /// `sofi-compile-tests`; here only what the scripts layout adds is pinned: package
    /// qualified module paths and renamed tags.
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
        let generated = elements.generate().unwrap().to_string();
        let pinned: Vec<&str> = generated
            .lines()
            .filter(|line| line.contains("MODULE:") || line.contains("\"acme-"))
            .collect();
        insta::assert_snapshot!(name, pinned.join("\n"));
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
            "pub const IMPORT_MAP_TAG",
            "pub const MODULE",
            "pub const DEPENDENCIES",
            "pub enum Tag {",
            "fn module_imports(",
            "fn import_map(",
            "fn preload_tags(",
            "fn script_tags(",
            "fn fouc_css_for(",
            "fn head_tags(",
            "fn render_page<",
            "fn import_map_markup(",
            "fn preload_tags_markup(",
            "fn script_tags_markup(",
            "fn head_markup(",
            "fn bundle_head_markup(",
            "fn render_page_markup<",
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

    #[rstest]
    #[case::webawesome(
        scripts_webawesome::Tag::WaDialog.name(),
        "wa-dialog",
        &scripts_webawesome::module_imports(&[scripts_webawesome::Tag::WaDialog]),
        &[
            "@awesome.me/webawesome/dist/components/dialog/dialog.js",
            "@awesome.me/webawesome/dist/components/button/button.js",
            "@awesome.me/webawesome/dist/components/icon/icon.js",
            "@awesome.me/webawesome/dist/components/spinner/spinner.js",
        ],
    )]
    #[case::material_exports(
        scripts_material::Tag::MdDialog.name(),
        "md-dialog",
        &scripts_material::module_imports(&[scripts_material::Tag::MdDialog]),
        &["@material/web/dialog/dialog.js"],
    )]
    #[case::filtered_dialog(
        scripts_dialog::Tag::SlDialog.name(),
        "sl-dialog",
        &scripts_dialog::module_imports(&[scripts_dialog::Tag::SlDialog]),
        &[DIALOG_JS, ICON_BUTTON_JS, ICON_JS],
    )]
    #[case::filtered_icon_button(
        scripts_dialog::Tag::SlIconButton.name(),
        "sl-icon-button",
        &scripts_dialog::module_imports(&[scripts_dialog::Tag::SlIconButton]),
        &[ICON_BUTTON_JS, ICON_JS],
    )]
    #[case::filtered_icon(
        scripts_dialog::Tag::SlIcon.name(),
        "sl-icon",
        &scripts_dialog::module_imports(&[scripts_dialog::Tag::SlIcon]),
        &[ICON_JS],
    )]
    #[case::shoelace_icon_button(
        scripts_shoelace::Tag::SlIconButton.name(),
        "sl-icon-button",
        &scripts_shoelace::module_imports(&[scripts_shoelace::Tag::SlIconButton]),
        &[ICON_BUTTON_JS, ICON_JS],
    )]
    #[case::shoelace_icon(
        scripts_shoelace::Tag::SlIcon.name(),
        "sl-icon",
        &scripts_shoelace::module_imports(&[scripts_shoelace::Tag::SlIcon]),
        &[ICON_JS],
    )]
    fn script_tags_resolve_names_and_module_imports(
        #[case] tag_name: &str,
        #[case] expected_tag: &str,
        #[case] imports: &[&str],
        #[case] expected_imports: &[&str],
    ) {
        assert_eq!(tag_name, expected_tag);
        assert_eq!(imports, expected_imports);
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
    #[test]
    fn a_bad_dependency_is_a_diagnostic(#[case] manifest: &str, #[case] expected: Diagnostic) {
        let diagnostics: Vec<Diagnostic> =
            Elements::new(manifest).generate().unwrap().diagnostics().cloned().collect();
        assert_eq!(diagnostics, [expected]);
    }

    #[test]
    fn import_map_tag_fouc_css_for_and_head_tags_compose_head_assets() {
        use scripts_shoelace::{
            IMPORT_MAP_TAG, Tag, fouc_css_for, head_tags, import_map, script_tags,
        };
        assert_eq!(IMPORT_MAP_TAG, import_map());
        assert_eq!(fouc_css_for(&[]), "");
        assert_eq!(head_tags(&[]), IMPORT_MAP_TAG);

        let tags = [Tag::SlIcon, Tag::SlDialog, Tag::SlIcon];
        let expected_css = format!("{}{}", Tag::SlIcon.fouc_css(), Tag::SlDialog.fouc_css());
        assert_eq!(fouc_css_for(&tags), expected_css);
        assert_eq!(
            head_tags(&tags),
            format!(
                "{IMPORT_MAP_TAG}{}<style>{expected_css}</style>{}",
                scripts_shoelace::preload_tags(&tags),
                script_tags(&tags)
            ),
        );
    }

    #[test]
    fn preload_tags_emit_deduplicated_modulepreload_links() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = dir.path().join("package.json");
        fixture::write(
            &pkg,
            r#"{
                "name": "@ui/kit",
                "version": "1.2.3",
                "exports": { "./dist/*.js": "./dist/*.js" }
            }"#,
        )
        .unwrap();
        let manifest = dir.path().join("custom-elements.json");
        fixture::write(
            &manifest,
            r#"{"modules":[
                {"path":"dist/button.js","declarations":[{"name":"UiButton","customElement":true,"tagName":"ui-button"}]},
                {"path":"dist/card.js","declarations":[{"name":"UiCard","customElement":true,"tagName":"ui-card","dependencies":["ui-button"]}]}
            ]}"#,
        )
        .unwrap();

        let code = Elements::new(&manifest).generate().unwrap().to_string();
        assert!(
            code.contains(r#"<link rel="modulepreload" href=""#)
                || code.contains("pub fn preload_tags")
        );
        assert!(code.contains("/vendor/@ui/kit@1.2.3/dist/card.js"));
        assert!(code.contains("/vendor/@ui/kit@1.2.3/dist/button.js"));

        let bundled_code = Elements::new(&manifest)
            .bundle_url(Some("/vendor/bundle.a1b2c3d4e5f6.js".to_owned()))
            .generate()
            .unwrap()
            .to_string();
        assert!(
            bundled_code
                .contains(r#"\"@ui/kit/dist/button.js\":\"/vendor/bundle.a1b2c3d4e5f6.js\""#)
        );
        assert!(
            bundled_code.contains(r#"\"@ui/kit/dist/card.js\":\"/vendor/bundle.a1b2c3d4e5f6.js\""#)
        );
    }

    fn render_nested_page() -> (String, (String, String)) {
        use scripts_shoelace::{SlButton, SlDialog, SlIcon, render_page};
        let first = SlButton::new().to_string();
        let inner = render_page(|| SlIcon::new().to_string());
        let dialog = SlDialog::new().children(SlButton::new()).to_string();
        (format!("{first}{dialog}"), inner)
    }

    #[test]
    fn render_page_collects_rendered_tags_and_isolates_nested_calls() {
        use scripts_shoelace::{IMPORT_MAP_TAG, Tag, head_tags, render_page};
        let (empty_out, empty_head) = render_page(|| "plain");
        assert_eq!(empty_out, "plain");
        assert_eq!(empty_head, IMPORT_MAP_TAG);

        let ((outer_out, (inner_out, inner_head)), outer_head) = render_page(render_nested_page);
        assert!(outer_out.contains("<sl-button></sl-button>"));
        assert!(outer_out.contains("<sl-dialog><sl-button></sl-button></sl-dialog>"));
        assert_eq!(inner_out, "<sl-icon></sl-icon>");
        assert_eq!(inner_head, head_tags(&[Tag::SlIcon]));
        assert_eq!(outer_head, head_tags(&[Tag::SlButton, Tag::SlDialog, Tag::SlIcon]));
    }

    #[test]
    fn render_page_tracks_tags_across_multiple_bitset_words() {
        use scripts_webawesome::{Tag, WaButton, WaZoomableFrame, head_tags, render_page};
        let (out, head) = render_page(|| format!("{}{}", WaButton::new(), WaZoomableFrame::new()));
        assert_eq!(out, "<wa-button></wa-button><wa-zoomable-frame></wa-zoomable-frame>");
        assert_eq!(head, head_tags(&[Tag::WaButton, Tag::WaZoomableFrame]));
    }

    fn panic_inner_render() -> String {
        drop(scripts_shoelace::SlDialog::new().to_string());
        panic!("simulated template panic");
    }

    fn render_outer(send: PageSender) {
        let _outer = OuterPage { output: scripts_shoelace::SlButton::new().to_string(), send };
        drop(scripts_shoelace::render_page(panic_inner_render));
    }

    #[test]
    fn render_page_restores_outer_tags_if_inner_render_panics() {
        use scripts_shoelace::{Tag, head_tags, render_page};
        let (send, receive) = std::sync::mpsc::channel();
        let worker = fixture::worker(move || render_page(|| render_outer(send))).unwrap();
        let panic = worker.join().unwrap_err();
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"simulated template panic"));
        let (outer_out, tags) = receive.recv().unwrap();
        assert_eq!(tags, [Tag::SlButton, Tag::SlDialog]);
        let outer_head = head_tags(&tags);
        assert_eq!(outer_out, "<sl-button></sl-button>");
        assert_eq!(outer_head, head_tags(&[Tag::SlButton, Tag::SlDialog]));
    }

    #[test]
    fn features_layout_emits_ungated_tag_helpers_with_allow_dead_code_on_record() {
        let output = sofi::Codegen::features("elements", Elements::new(SHOELACE)).output().unwrap();
        let mod_rs = &output.files[std::path::Path::new("elements/mod.rs")];
        assert!(mod_rs.contains("pub enum Tag"));
        assert!(mod_rs.contains("pub fn render_page<"));
        assert!(mod_rs.contains("#[allow(dead_code)]\n    fn record(self)"));
    }
}
