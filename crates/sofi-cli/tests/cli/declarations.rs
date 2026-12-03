use super::{bin, stderr};

#[rstest::rstest]
#[case::esm("x.mjs", "x.d.mts", None)]
#[case::commonjs("x.cjs", "x.d.cts", None)]
#[case::javascript("x.js", "x.d.ts", None)]
#[case::esm_fallback("x.mjs", "x.d.ts", None)]
#[case::commonjs_fallback_reference("x.cjs", "x.d.ts", Some("element.js"))]
fn manifest_entry_uses_matching_declarations(
    #[case] module: &str,
    #[case] types: &str,
    #[case] referencing_module: Option<&str>,
) {
    let tmp = tempfile::tempdir().unwrap();
    let references: Vec<_> = referencing_module
        .map(|_| serde_json::json!({"name": "Mode", "module": module}))
        .into_iter()
        .collect();
    let path = referencing_module.unwrap_or(module);
    let manifest = serde_json::json!({"modules": [{
        "path": path,
        "declarations": [{"kind": "class", "name": "XA", "tagName": "x-a",
            "customElement": true, "attributes": [{"name": "mode", "type": {
                "text": "Mode", "references": references
            }}]}]
    }]});
    std::fs::write(tmp.path().join("manifest.json"), manifest.to_string()).unwrap();
    std::fs::write(tmp.path().join("x.d.ts"), "export type Mode = string;").unwrap();
    std::fs::write(tmp.path().join(types), "export type Mode = 'light' | 'dark';").unwrap();
    let output = bin()
        .current_dir(tmp.path())
        .args(["gen", "--manifest", "manifest.json", "-o", "bindings.rs"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let bindings = std::fs::read_to_string(tmp.path().join("bindings.rs")).unwrap();
    assert!(bindings.contains("pub fn mode(self, mode: impl Into<Mode>)"));
}
