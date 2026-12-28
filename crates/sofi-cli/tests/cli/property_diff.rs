use std::{io, path::Path};

fn manifest(path: &Path, ty: &str, readonly: bool, attribute: Option<&str>) -> io::Result<()> {
    let attributes: Vec<_> = attribute
        .map(|name| serde_json::json!({"name": name, "type": {"text": "string"}}))
        .into_iter()
        .collect();
    let json = serde_json::json!({
        "schemaVersion": "1.0.0",
        "modules": [{"kind": "javascript-module", "path": "x.js", "declarations": [{
            "kind": "class", "name": "X", "customElement": true, "tagName": "x-a",
            "attributes": attributes,
            "members": [{"kind": "field", "name": "count", "type": {"text": ty},
                         "readonly": readonly, "attribute": attribute}]
        }]}]
    });
    std::fs::write(path, json.to_string())
}

#[cfg(test)]
mod tests {
    use crate::{
        cli::{bin, property_diff::manifest},
        support::{stderr, stdout},
    };

    #[rstest::rstest]
    #[case::setter_removed(("number", false), ("number", true), None, (1, "major <x-a> property `count` setter removed"))]
    #[case::setter_added(("number", true), ("number", false), None, (0, "minor <x-a> property `count` setter added"))]
    #[case::getter_required(("number | null", true), ("number", true), None, (1, "major <x-a> property `count` getter return became required"))]
    #[case::reflected_getter_optional(("number", false), ("number | undefined", false), Some("data-count"), (1, "major <x-a> property `count` getter return became optional"))]
    #[case::equivalent_getter(("number | null", false), ("number | undefined", false), None, (0, ""))]
    #[case::reflected_js_value(("Blob | null", true), ("File | null", true), Some("data-count"), (0, ""))]
    #[case::reflected_element_to_js_value(("Element | null", true), ("File | null", true), Some("data-count"), (1, "major <x-a> property `count` getter type `Option<web_sys::Element>` → `Option<wasm_bindgen::JsValue>`"))]
    #[case::equivalent_writable_js_value(("Blob", false), ("File", false), None, (0, ""))]
    #[case::changed_writable_js_value(("Blob", false), ("Element", false), None, (1, "major <x-a> property `count` getter type `wasm_bindgen::JsValue` → `web_sys::Element`\nmajor <x-a> property `count` setter type `wasm_bindgen::JsValue` → `web_sys::Element`"))]
    fn diff_property_api(
        #[case] old: (&str, bool),
        #[case] new: (&str, bool),
        #[case] attribute: Option<&str>,
        #[case] expected: (i32, &str),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let before = dir.path().join("old.json");
        let after = dir.path().join("new.json");
        manifest(&before, old.0, old.1, attribute).unwrap();
        manifest(&after, new.0, new.1, attribute).unwrap();
        let result = bin().arg("diff").args([before, after]).output().unwrap();
        assert_eq!(result.status.code(), Some(expected.0), "{}", stderr(&result));
        assert_eq!(stdout(&result).trim(), expected.1);
    }
}
