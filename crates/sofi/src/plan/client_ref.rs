//! Checks generated client handles against manifests and resolved declarations.

#[cfg(test)]
mod tests {
    use sofi_codegen::{
        Leptos,
        engine::{ModuleImports, PreparedModule},
        ir::Element,
    };

    use crate::{
        manifest::declarations::{self, Declarations, Resolution},
        model::from_manifest::elements,
    };

    fn getter_body<'a>(code: &'a str, name: &str) -> &'a str {
        let (_, getter) = code.split_once(&["pub fn ", name, "("].concat()).unwrap();
        getter.split_once("\n    }").unwrap().0
    }

    fn assert_only_nullish_getter(code: &str, name: &str, allowed: &str, ty: &str) {
        let body = getter_body(code, name);
        assert!(body.contains(&["Result<Option<", ty, ">, wasm_bindgen::JsValue>"].concat()));
        assert!(body.contains(&["if ", allowed, " {\n            return Ok(None);"].concat()));
        assert!(body.contains("\n        Err(js_sys::TypeError::new("));
        assert!(!body.contains("fn decode("));
    }

    fn decodes_mixed(body: &str) -> bool {
        body.contains("Result<Option<wasm_bindgen::JsValue>, wasm_bindgen::JsValue>")
            && body.contains("if value.is_null() {\n            return Ok(None);")
            && body.contains("dyn_into(value)")
    }

    fn widget(elements: &[Element]) -> String {
        let input = PreparedModule {
            imports: Some(ModuleImports {
                json: r#"{"imports":{}}"#.to_owned(),
                preload_urls: std::collections::BTreeMap::new(),
            }),
            ..PreparedModule::new("widget.json", elements)
        };
        input.emit(&Leptos).unwrap().root.included()
    }

    fn generate_widget(
        manifest_json: &str,
        files: impl IntoIterator<Item = (std::path::PathBuf, declarations::DeclarationFile)>,
    ) -> String {
        let manifest = serde_json::from_str(manifest_json).unwrap();
        let package = Declarations::new("".into(), files.into_iter().collect(), None, None);
        let (elements, _) = elements(&manifest, Some(&package));
        widget(&elements)
    }

    #[test]
    fn required_host_getters_reject_nullish_values() {
        let caller = declarations::parse(
            include_str!("../../../../tests/fixtures/client-ref/required-hosts-widget.d.ts"),
            resolve_identity,
        );
        let definition = declarations::parse(
            include_str!("../../../../tests/fixtures/client-ref/required-hosts-identity.d.ts"),
            |_| Resolution::Nowhere(None),
        );
        let code = generate_widget(
            include_str!("../../../../tests/fixtures/client-ref/required-hosts.json"),
            [("widget.d.ts".into(), caller), ("identity.d.ts".into(), definition)],
        );
        let guard = "if value.is_null() || value.is_undefined()";
        assert!(
            ["host", "choice", "closed", "nested"]
                .iter()
                .all(|name| getter_body(&code, name).contains(guard))
        );
        assert!(
            ["raw", "anything", "mixed", "unresolved", "open"]
                .iter()
                .all(|name| !getter_body(&code, name).contains(guard))
        );
    }

    #[test]
    fn nullable_getters_check_presence_before_decoding() {
        let aliases = declarations::parse(
            include_str!("../../../../tests/fixtures/client-ref/nullable-getters-widget.d.ts"),
            |_| Resolution::Nowhere(None),
        );
        let code = generate_widget(
            include_str!("../../../../tests/fixtures/client-ref/nullable-getters.json"),
            [("widget.d.ts".into(), aliases)],
        );
        assert!(
            code.contains("pub fn label(&self) -> Result<Option<String>, wasm_bindgen::JsValue>")
        );
        assert!(code.contains(
            "pub fn node(&self) -> Result<Option<web_sys::Element>, wasm_bindgen::JsValue>"
        ));
        assert!(code.contains("pub fn both(&self) -> Result<Option<f64>, wasm_bindgen::JsValue>"));
        assert!(code.contains("pub fn count(&self) -> Result<Option<f64>, wasm_bindgen::JsValue>"));
        let body = |name: &str| getter_body(&code, name);
        let null = "if value.is_null() {\n            return Ok(None);";
        let undefined = "if value.is_undefined() {\n            return Ok(None);";
        let reject_null = "if value.is_null() {\n            return Err(";
        let reject_undefined = "if value.is_undefined() {\n            return Err(";
        assert!(
            ["label", "raw", "count"]
                .map(body)
                .iter()
                .all(|text| text.contains(null) && text.contains(reject_undefined))
        );
        assert!(body("node").contains(undefined) && body("node").contains(reject_null));
        assert!(body("both").contains("if value.is_null() || value.is_undefined() {"));
    }

    fn resolve_identity(specifier: &str) -> Resolution {
        [("./identity.js", "identity.d.ts")]
            .into_iter()
            .find(|(name, _)| *name == specifier)
            .map(|(_, file)| Resolution::Found(file.into()))
            .unwrap_or(Resolution::Nowhere(None))
    }

    #[test]
    fn exclusively_nullish_getters_reject_every_other_value() {
        let aliases = declarations::parse(
            include_str!("../../../../tests/fixtures/client-ref/exclusively-nullish-widget.d.ts"),
            resolve_identity,
        );
        let identity = declarations::parse(
            include_str!("../../../../tests/fixtures/client-ref/exclusively-nullish-identity.d.ts"),
            |_| Resolution::Found("identity.d.ts".into()),
        );
        let code = generate_widget(
            include_str!("../../../../tests/fixtures/client-ref/exclusively-nullish.json"),
            [("widget.d.ts".into(), aliases), ("identity.d.ts".into(), identity)],
        );
        assert_only_nullish_getter(&code, "nothing", "value.is_null()", "String");
        assert_only_nullish_getter(
            &code,
            "missing",
            "value.is_undefined()",
            "wasm_bindgen::JsValue",
        );
        let either = "value.is_null() || value.is_undefined()";
        assert_only_nullish_getter(&code, "either", either, "wasm_bindgen::JsValue");
        assert_only_nullish_getter(&code, "resolved", either, "wasm_bindgen::JsValue");
        assert_only_nullish_getter(&code, "expanded", "value.is_null()", "wasm_bindgen::JsValue");
        assert_only_nullish_getter(&code, "indirect", "value.is_null()", "wasm_bindgen::JsValue");
        assert_only_nullish_getter(&code, "external", "value.is_null()", "wasm_bindgen::JsValue");
        assert!(code.contains("nothing: Option<leptos::prelude::Signal<String>>"));
        assert!(
            ["direct", "aliased", "imported", "buffer", "recursive", "cyclic", "record"]
                .iter()
                .map(|name| getter_body(&code, name))
                .all(decodes_mixed)
        );
        assert!(
            ["mixed", "blank"]
                .iter()
                .all(|name| getter_body(&code, name).contains("dyn_into(value)"))
        );
    }

    #[test]
    fn colliding_handles_and_members_keep_distinct_names() {
        let manifest = serde_json::from_value(serde_json::json!({
            "modules": [{"path": "widget.js", "declarations": [
                {"customElement": true, "name": "Widget", "tagName": "x-widget", "members": [
                    {"kind": "method", "name": "asRef"}, {"kind": "method", "name": "type"},
                    {"kind": "field", "name": "as-ref", "readonly": true, "type": {"text": "boolean"}}
                ]},
                {"customElement": true, "name": "WidgetRef", "tagName": "x-widget-ref"}
            ]}]
        })).unwrap();
        let (elements, _) = elements(&manifest, None);
        let text = widget(&elements);
        assert!(text.contains("pub struct XWidgetRef2(web_sys::Element)"));
        assert!(text.contains("pub fn as_ref_2("));
        assert!(text.contains("pub fn r#type("));
        assert!(text.contains("pub fn as_ref_3(&self) -> Result<bool, wasm_bindgen::JsValue>"));
    }
}
