#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]
//! Import specifiers and script registration from real manifests, observed
//! through the generated `Tag`, `module_imports` and `script_tags`.

use generated::{
    scripts_acme,
    scripts_dialog,
    scripts_material,
    scripts_shoelace,
    scripts_webawesome,
};
use sofi_core::{Diagnostic, html::Elements};

#[expect(
    clippy::cognitive_complexity,
    clippy::doc_lazy_continuation,
    clippy::doc_markdown,
    clippy::doc_overindented_list_items,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
pub mod generated {
    #[path = "../generated/scripts_acme.rs"] pub mod scripts_acme;
    #[path = "../generated/scripts_dialog.rs"] pub mod scripts_dialog;
    #[path = "../generated/scripts_material.rs"] pub mod scripts_material;
    #[path = "../generated/scripts_shoelace.rs"] pub mod scripts_shoelace;
    #[path = "../generated/scripts_webawesome.rs"] pub mod scripts_webawesome;
}

const SHOELACE: &str = "tests/fixtures/scripts/shoelace/custom-elements.json";
const DIALOG_JS: &str = "@shoelace-style/shoelace/dist/components/dialog/dialog.js";
const ICON_BUTTON_JS: &str =
    "@shoelace-style/shoelace/dist/components/icon-button/icon-button.js";
const ICON_JS: &str = "@shoelace-style/shoelace/dist/components/icon/icon.js";

/// A fresh generation equals the checked-in module the tests compile.
fn assert_current(
    elements: &Elements,
    checked_in: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    assert!(
        elements.generate()?.to_string() == checked_in,
        "generated file is stale"
    );
    Ok(())
}

#[test]
fn checked_in_modules_are_current() -> Result<(), Box<dyn std::error::Error>> {
    assert_current(
        &Elements::new(SHOELACE),
        include_str!("generated/scripts_shoelace.rs"),
    )?;
    assert_current(
        &Elements::new(SHOELACE).only(["sl-dialog"]),
        include_str!("generated/scripts_dialog.rs"),
    )?;
    assert_current(
        &Elements::new(SHOELACE).rename("sl-*", "acme-*"),
        include_str!("generated/scripts_acme.rs"),
    )?;
    assert_current(
        &Elements::new("tests/fixtures/scripts/webawesome/custom-elements.json"),
        include_str!("generated/scripts_webawesome.rs"),
    )?;
    assert_current(
        &Elements::new("tests/fixtures/scripts/material/custom-elements.json"),
        include_str!("generated/scripts_material.rs"),
    )
}

#[test]
fn shoelace_dialog_pulls_in_icon_button() {
    use scripts_shoelace::{SlDialog, Tag, module_imports, script_tags};
    assert_eq!(Tag::SlDialog.name(), "sl-dialog");
    assert_eq!(SlDialog::MODULE, DIALOG_JS);
    assert_eq!(SlDialog::DEPENDENCIES, ["sl-icon-button"]);
    assert_eq!(
        module_imports(&[Tag::SlDialog]),
        [DIALOG_JS, ICON_BUTTON_JS, ICON_JS]
    );
    assert_eq!(
        script_tags(&[Tag::SlDialog], "/base"),
        format!(
            r#"<script type="module" src="/base/{DIALOG_JS}"></script><script type="module" src="/base/{ICON_BUTTON_JS}"></script><script type="module" src="/base/{ICON_JS}"></script>"#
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
    assert_eq!(
        module_imports(&[Tag::MdDialog]),
        ["@material/web/dialog/dialog.js"]
    );
}

#[test]
fn filtered_out_dependencies_keep_their_modules() {
    use scripts_dialog::{Tag, module_imports};
    assert_eq!(
        module_imports(&[Tag::SlDialog]),
        [DIALOG_JS, ICON_BUTTON_JS, ICON_JS]
    );
    assert_eq!(
        module_imports(&[Tag::SlIconButton]),
        [ICON_BUTTON_JS, ICON_JS]
    );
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
        module_imports(&[Tag::SlDialog]),
        [DIALOG_JS, ICON_BUTTON_JS, ICON_JS]
    );
}

#[test]
fn unknown_dependency_is_a_diagnostic() -> Result<(), Box<dyn std::error::Error>> {
    let diagnostics: Vec<Diagnostic> =
        Elements::new("tests/fixtures/unknown-dependency.json")
            .generate()?
            .diagnostics()
            .cloned()
            .collect();
    assert_eq!(
        diagnostics,
        [Diagnostic::UnknownDependency {
            tag: "x-a".parse()?,
            dependency: "x-missing".parse()?,
        }]
    );
    Ok(())
}

#[test]
fn invalid_dependency_is_a_diagnostic() -> Result<(), Box<dyn std::error::Error>> {
    let diagnostics: Vec<Diagnostic> =
        Elements::new("tests/fixtures/invalid-dependency.json")
            .generate()?
            .diagnostics()
            .cloned()
            .collect();
    assert_eq!(
        diagnostics,
        [Diagnostic::InvalidDependency {
            tag: "x-a".parse()?,
            dependency: "Not A Tag".to_owned(),
        }]
    );
    Ok(())
}
