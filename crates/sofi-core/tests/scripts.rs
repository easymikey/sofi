//! Import specifiers and script registration from real manifests.
#![expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]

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
    assert!(code.contains("pub fn script_tags(tags: &[Tag], base: &str) -> String"));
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
        tag: "x-a".parse().unwrap(),
        dependency: "x-missing".parse().unwrap(),
    }));
}

#[test]
fn invalid_dependency_is_a_diagnostic() {
    let generated = Elements::new("tests/fixtures/invalid-dependency.json").generate();
    let diagnostics: Vec<Diagnostic> = generated
        .map(|generated| generated.diagnostics().cloned().collect())
        .unwrap_or_default();
    assert_eq!(
        diagnostics,
        [Diagnostic::InvalidDependency {
            tag: "x-a".parse().unwrap(),
            dependency: "Not A Tag".to_owned(),
        }]
    );
}

/// `code` without white space and braces, so the row layout does not matter.
fn compact(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '{' | '}'))
        .collect()
}

#[test]
fn tag_enum_names_each_script_tag() {
    let code = compact(&code(&Elements::new(
        "tests/fixtures/scripts/shoelace/custom-elements.json",
    )));
    assert!(code.contains("pubenumTag"), "{code}");
    assert!(code.contains(
        r#"Self::SlDialog=>("sl-dialog","@shoelace-style/shoelace/dist/components/dialog/dialog.js",&[Self::SlIconButton]"#
    ));
}

#[test]
fn tag_enum_includes_filtered_out_dependencies() {
    let code = compact(&code(
        &Elements::new("tests/fixtures/scripts/shoelace/custom-elements.json")
            .only(["sl-dialog"]),
    ));
    assert!(code.contains(
        r#"Self::SlIcon=>("sl-icon","@shoelace-style/shoelace/dist/components/icon/icon.js",&[]"#
    ));
}

#[test]
fn tag_enum_names_the_renamed_tag() {
    let code = compact(&code(
        &Elements::new("tests/fixtures/scripts/shoelace/custom-elements.json")
            .rename("sl-*", "acme-*"),
    ));
    assert!(code.contains(
        r#"Self::SlDialog=>("acme-dialog","@shoelace-style/shoelace/dist/components/dialog/dialog.js",&[Self::SlIconButton]"#
    ));
}
