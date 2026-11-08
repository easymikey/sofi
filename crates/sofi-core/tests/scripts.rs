//! Import specifiers and script registration from real manifests.

use sofi_core::{Diagnostic, html::Elements};

/// The code generated for `elements`, or the errors as text.
fn code(elements: &Elements) -> String {
    elements.generate().map_or_else(
        |errors| errors.to_string(),
        |generated| generated.to_string(),
    )
}

#[test]
fn shoelace_dialog_pulls_in_icon_button() {
    let code = code(&Elements::new(
        "tests/fixtures/scripts/shoelace/custom-elements.json",
    ));
    assert!(code.contains(
        r#"pub const MODULE: &str = "@shoelace-style/shoelace/dist/components/dialog/dialog.js";"#
    ));
    assert!(code.contains(r#"pub const DEPENDENCIES: &[&str] = &["sl-icon-button"];"#));
    assert!(code.contains("pub fn script_tags(tags: &[&str], base: &str) -> String"));
}

#[test]
fn webawesome_uses_the_definition_export() {
    let code = code(&Elements::new(
        "tests/fixtures/scripts/webawesome/custom-elements.json",
    ));
    assert!(code.contains(
        r#"pub const MODULE: &str = "@awesome.me/webawesome/dist/components/dialog/dialog.js";"#
    ));
}

#[test]
fn material_web_maps_through_exports() {
    let code = code(&Elements::new(
        "tests/fixtures/scripts/material/custom-elements.json",
    ));
    assert!(
        code.contains(r#"pub const MODULE: &str = "@material/web/dialog/dialog.js";"#)
    );
}

#[test]
fn filtered_out_dependencies_keep_their_modules() {
    let code = code(
        &Elements::new("tests/fixtures/scripts/shoelace/custom-elements.json")
            .only(["sl-dialog"]),
    );
    assert!(!code.contains("pub struct SlIconButton"));
    assert!(
        code.contains(
            r#""@shoelace-style/shoelace/dist/components/icon-button/icon-button.js""#
        ),
        "{code}"
    );
    assert!(
        code.contains(r#""@shoelace-style/shoelace/dist/components/icon/icon.js""#)
    );
}

#[test]
fn unknown_dependency_is_a_diagnostic() {
    let generated = Elements::new("tests/fixtures/unknown-dependency.json").generate();
    let diagnostics: Vec<Diagnostic> = generated
        .map(|generated| generated.diagnostics().cloned().collect())
        .unwrap_or_default();
    assert!(diagnostics.contains(&Diagnostic::UnknownDependency {
        tag: "x-a".to_owned(),
        dependency: "x-missing".to_owned(),
    }));
}
