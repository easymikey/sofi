//! Import specifiers and script registration from real manifests.

fn generate(manifest: &str, package_json: &str) -> String {
    let path = format!("{}/tests/fixtures/{manifest}", env!("CARGO_MANIFEST_DIR"));
    let json = std::fs::read_to_string(&path).unwrap_or_default();
    let options = sofi_core::Options {
        package_json: Some(package_json),
        ..sofi_core::Options::default()
    };
    sofi_core::generate_with(&json, manifest, &options)
        .map_or_else(|error| error.to_string(), |generated| generated.code)
}

#[test]
fn shoelace_dialog_pulls_in_icon_button() {
    let code = generate(
        "shoelace-2.20.1.json",
        r#"{"name": "@shoelace-style/shoelace",
            "customElements": "dist/custom-elements.json",
            "exports": {".": {"import": "./dist/shoelace.js"}, "./dist/*": "./dist/*"}}"#,
    );
    assert!(code.contains(
        r#"pub const MODULE: &str = "@shoelace-style/shoelace/dist/components/dialog/dialog.js";"#
    ));
    assert!(code.contains(r#"pub const DEPENDENCIES: &[&str] = &["sl-icon-button"];"#));
    assert!(code.contains("pub fn script_tags(tags: &[&str], base: &str) -> String"));
}

#[test]
fn webawesome_uses_the_definition_export() {
    let code = generate(
        "webawesome-3.14.0.json",
        r#"{"name": "@awesome.me/webawesome",
            "customElements": "dist/custom-elements.json",
            "exports": {"./dist/*": "./dist/*"}}"#,
    );
    assert!(code.contains(
        r#"pub const MODULE: &str = "@awesome.me/webawesome/dist/components/dialog/dialog.js";"#
    ));
}

#[test]
fn material_web_maps_through_exports() {
    let code = generate(
        "material-web-2.5.0.json",
        r#"{"name": "@material/web",
            "customElements": "custom-elements.json",
            "exports": {"./*.js": "./*.js"}}"#,
    );
    assert!(
        code.contains(r#"pub const MODULE: &str = "@material/web/dialog/dialog.js";"#)
    );
}

#[test]
fn filtered_out_dependencies_keep_their_modules() {
    let path = format!(
        "{}/tests/fixtures/shoelace-2.20.1.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let json = std::fs::read_to_string(&path).unwrap_or_default();
    let tags = ["sl-dialog".to_owned()];
    let options = sofi_core::Options {
        package_json: Some(
            r#"{"name": "@shoelace-style/shoelace",
                "customElements": "dist/custom-elements.json",
                "exports": {"./dist/*": "./dist/*"}}"#,
        ),
        tags: &tags,
        ..sofi_core::Options::default()
    };
    let generated = sofi_core::generate_with(&json, "shoelace", &options);
    let code =
        generated.map_or_else(|error| error.to_string(), |generated| generated.code);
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
    let json = r#"{"schemaVersion": "1.0.0", "modules": [{"kind": "javascript-module",
        "path": "x.js", "declarations": [{"kind": "class", "name": "X",
        "customElement": true, "tagName": "x-a", "dependencies": ["x-missing"]}]}]}"#;
    let generated = sofi_core::generate_with(json, "x", &sofi_core::Options::default());
    let diagnostics = generated
        .map(|generated| generated.diagnostics)
        .unwrap_or_default();
    assert!(
        diagnostics.contains(&sofi_core::Diagnostic::UnknownDependency {
            tag: "x-a".to_owned(),
            dependency: "x-missing".to_owned(),
        })
    );
}
