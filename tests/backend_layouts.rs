#[cfg(test)]
mod tests {
    use std::path::Path;

    use rstest::rstest;
    use sofi::{Backend, Codegen, Elements, Html};
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    use sofi::{CodegenOutput, Errors};
    use sofi_test_common::fixture;

    use crate::support::Layout;

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    fn button_output<B: Backend + Default>(
        layout: Layout<Elements<B>>,
    ) -> Result<CodegenOutput, Errors> {
        layout("elements", Elements::new("fixtures/button.json")).output()
    }

    #[cfg(feature = "dioxus")]
    #[rstest]
    #[case::file(Codegen::file)]
    #[case::modules(Codegen::modules)]
    #[case::features(Codegen::features)]
    fn dioxus_generates_in_every_layout(#[case] layout: Layout<sofi::dioxus::Elements>) {
        button_output(layout).unwrap();
    }

    #[cfg(feature = "leptos")]
    #[rstest]
    #[case::file(Codegen::file)]
    #[case::modules(Codegen::modules)]
    #[case::features(Codegen::features)]
    fn leptos_generates_in_every_layout(#[case] layout: Layout<sofi::leptos::Elements>) {
        button_output(layout).unwrap();
    }

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    #[rstest]
    #[cfg_attr(feature = "dioxus", case::dioxus(button_output::<sofi::dioxus::Dioxus>(Codegen::features)))]
    #[cfg_attr(feature = "leptos", case::leptos(button_output::<sofi::leptos::Leptos>(Codegen::features)))]
    fn each_component_is_behind_its_tag(#[case] output: Result<CodegenOutput, Errors>) {
        let mod_rs =
            output.unwrap().files.get(Path::new("elements/mod.rs")).cloned().unwrap_or_default();
        assert!(mod_rs.contains("#[cfg(feature = \"sl-button\")]"), "{mod_rs}");
        assert!(mod_rs.contains("pub fn SlButton("), "{mod_rs}");
        assert!(
            mod_rs.contains("#[cfg(any(feature = \"sl-button\"))]\n    use super::*;"),
            "{mod_rs}"
        );
    }

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    #[rstest]
    #[cfg_attr(feature = "leptos", case::leptos(binding_source::<sofi::leptos::Leptos>))]
    #[cfg_attr(feature = "dioxus", case::dioxus(binding_source::<sofi::dioxus::Dioxus>))]
    fn bindings_require_writable_values_and_matching_events(#[case] generate: fn(&Path) -> String) {
        let fixture = tempfile::tempdir().unwrap();
        let manifest = fixture.path().join("custom-elements.json");
        fixture::write(&manifest, r#"{"modules":[{"path":"kit.js","declarations":[
            {"name":"Field","customElement":true,"tagName":"x-field","attributes":[{"name":"bind-value"}],
             "members":[{"kind":"field","name":"value","type":{"text":"boolean"}}],"events":[{"name":"x-change"}]},
            {"name":"ReadOnly","customElement":true,"tagName":"x-readonly",
             "members":[{"kind":"field","name":"value","readonly":true}],"events":[{"name":"change"}]},
            {"name":"Theme","customElement":true,"tagName":"x-theme",
             "attributes":[{"name":"value"}],"events":[{"name":"theme-change"}]}
        ]}]}"#).unwrap();
        let source = generate(&manifest);
        assert!(source.contains("bind_value_2: Option<"));
        assert_eq!(source.matches("Synchronizes the host's live").count(), 1);
        assert!(source.contains("value.as_bool()"));
    }

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    #[rstest]
    #[cfg_attr(feature = "leptos", case::leptos(binding_source::<sofi::leptos::Leptos>))]
    #[cfg_attr(feature = "dioxus", case::dioxus(binding_source::<sofi::dioxus::Dioxus>))]
    fn nullable_bindings_preserve_an_unchanged_absence(#[case] generate: fn(&Path) -> String) {
        let source = generate(Path::new("fixtures/binding-locals.json"));
        let compact = source.split_whitespace().collect::<String>();
        assert!(compact.contains(".filter(|value|!(current.is_undefined()&&value.is_null()))"));
        assert!(compact.contains("ifvalue.is_null()||value.is_undefined(){Some(None)}"));
        assert!(compact.contains("map_or(wasm_bindgen::JsValue::NULL,"));
        assert!(compact.contains("map_or(wasm_bindgen::JsValue::UNDEFINED,"));
    }

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    #[rstest]
    #[cfg_attr(feature = "dioxus", case::dioxus(host_source::<sofi::dioxus::Dioxus>, "handlers:Option<wasm_bindgen::JsValue>"))]
    #[cfg_attr(feature = "leptos", case::leptos(host_source::<sofi::leptos::Leptos>, "handlers:Option<leptos::prelude::Signal<wasm_bindgen::JsValue,leptos::prelude::LocalStorage>"))]
    fn only_a_callable_host_value_has_a_function_getter(
        #[case] generate: fn(&Path) -> String,
        #[case] handlers_prop: &str,
    ) {
        let fixture = tempfile::tempdir().unwrap();
        let manifest = fixture.path().join("custom-elements.json");
        fixture::write(
            &manifest,
            r#"{"modules":[{"path":"kit.js","declarations":[
            {"name":"Field","customElement":true,"tagName":"x-field","members":[
                {"kind":"field","name":"handler","type":{"text":"null | (() => void)"}},
                {"kind":"field","name":"handlers","type":{"text":"Array<() => void>"}},
                {"kind":"field","name":"callbacks","type":{"text":"Callbacks"}},
                {"kind":"field","name":"local","type":{"text":"Function"}},
                {"kind":"field","name":"mixed","type":{"text":"Date | (() => void)"}}
            ]}]}]}"#,
        )
        .unwrap();
        fixture::write(
            fixture.path().join("kit.d.ts"),
            "export type Callbacks = Array<() => void>; export type Function = boolean;",
        )
        .unwrap();
        let source = generate(&manifest).split_whitespace().collect::<String>();
        assert!(source.contains("fnhandler(&self)->Result<Option<js_sys::Function>"));
        assert!(source.contains("fnhandlers(&self)->Result<wasm_bindgen::JsValue,"));
        assert!(source.contains("fnmixed(&self)->Result<wasm_bindgen::JsValue,"));
        assert!(source.contains("fncallbacks(&self)->Result<wasm_bindgen::JsValue,"));
        assert!(source.contains("fnlocal(&self)->Result<bool,"));
        assert!(source.contains(handlers_prop));
    }

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    fn host_source<B: Backend + Default>(manifest: &Path) -> String {
        Elements::<B>::new(manifest)
            .types(manifest.parent().unwrap())
            .generate()
            .unwrap()
            .to_string()
    }

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    fn binding_source<B: Backend + Default>(manifest: &Path) -> String {
        Elements::<B>::new(manifest).generate().unwrap().to_string()
    }

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    #[rstest]
    #[cfg_attr(feature = "leptos", case::leptos(binding_source::<sofi::leptos::Leptos>))]
    #[cfg_attr(feature = "dioxus", case::dioxus(binding_source::<sofi::dioxus::Dioxus>))]
    fn bindings_use_the_public_js_field_name(
        #[case] generate: fn(&Path) -> String,
        #[values(true, false)] readonly: bool,
        #[values(None, Some("data-value"), Some("value"))] attribute: Option<&str>,
        #[values(("value", "value"), ("displayValue", "display_value"))] names: (&str, &str),
    ) {
        let (field, getter) = names;
        let fixture = tempfile::tempdir().unwrap();
        let manifest = fixture.path().join("custom-elements.json");
        let cem = serde_json::json!({"modules": [{"path": "field.js", "declarations": [{
            "name": "Field", "customElement": true, "tagName": "x-field",
            "members": [{"kind": "field", "name": field, "type": {"text": "string"},
                "attribute": attribute, "readonly": readonly}],
            "events": [{"name": "change"}]
        }]}]});
        fixture::write(&manifest, cem.to_string()).unwrap();
        let source = generate(&manifest);
        assert_eq!(source.contains("bind_value: Option<"), !readonly && field == "value");
        assert!(source.contains("on_change: Option<"));
        assert!(source.contains(&format!("pub fn {getter}(&self) -> Result<String,")));
    }

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    #[rstest]
    #[cfg_attr(feature = "leptos", case::leptos(Elements::<sofi::leptos::Leptos>::new))]
    #[cfg_attr(feature = "dioxus", case::dioxus(Elements::<sofi::dioxus::Dioxus>::new))]
    fn component_backends_sanitize_tags_braces_and_omit_setters<B: Backend + Default>(
        #[case] elements: fn(&'static str) -> Elements<B>,
    ) {
        let injected = elements("fixtures/injected-tag.json").generate();
        let invalid = |tag: &str| sofi::Diagnostic::InvalidTag {
            tag: tag.to_owned(),
            module: "x.js".to_owned(),
        };
        assert_eq!(
            injected.as_ref().map(|g| g.diagnostics.clone()).map_err(ToString::to_string),
            Ok(vec![invalid("x-{include_str!(\"/etc/passwd\")}"), invalid("x-a!env!(\"home\")")])
        );
        let code = injected.map(|g| g.to_string());
        assert!(code.as_ref().is_ok_and(|c| !c.contains("include_str") && !c.contains("env!")));

        let braced = elements("fixtures/brace-names.json").generate().unwrap();
        let bad = sofi::Diagnostic::InvalidName {
            tag: "x-a".parse().unwrap(),
            name: "{std::process::abort()}".to_owned(),
        };
        assert_eq!(braced.diagnostics().collect::<Vec<_>>(), [&bad, &bad]);
        let braced_code = braced.to_string();
        let live: Vec<_> = braced_code
            .lines()
            .map(str::trim_start)
            .filter(|l| l.contains("abort") && !l.starts_with("///") && !l.starts_with("name: \""))
            .collect();
        assert_eq!(live, Vec::<&str>::new());
        assert!(braced_code.contains("\"fine\""), "{braced_code}");

        let button = elements("fixtures/button.json").generate().unwrap().to_string();
        let public_fns: Vec<_> = button
            .lines()
            .map(str::trim_start)
            .filter(|line| line.starts_with("pub fn "))
            .collect();
        assert_eq!(
            public_fns,
            [
                "pub fn as_str(&self) -> &str {",
                "pub fn as_str(&self) -> &str {",
                "pub fn as_str(&self) -> &str {",
                "pub fn SlButton(",
            ]
        );
        assert_eq!(button.matches("__sofi_").count(), 0);
    }

    #[rstest]
    #[case::file(Codegen::file, "elements")]
    #[case::modules(Codegen::modules, "elements/mod.rs")]
    #[case::features(Codegen::features, "elements/mod.rs")]
    fn each_layout_keeps_braces_in_the_manifest_banner(
        #[case] layout: Layout<Elements<Html>>,
        #[case] root: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let name = "{ SlButton }.json";
        let manifest = dir.path().join(name);
        fixture::write(&manifest, include_str!("fixtures/button.json")).unwrap();
        let output = layout("elements", Elements::new(manifest)).output().unwrap();
        let shared = &output.files[Path::new(root)];
        assert!(shared.lines().next().unwrap().contains(name));
        syn::parse_file(shared).unwrap();
    }

    #[rstest]
    #[case::html(Elements::<Html>::new)]
    #[cfg_attr(feature = "maud", case::maud(sofi::maud::Elements::new))]
    fn backends_reject_injected_tags_and_braces<B: Backend + Default>(
        #[case] elements: fn(&'static str) -> Elements<B>,
    ) {
        let injected = elements("fixtures/injected-tag.json").generate().unwrap();
        let invalid = |tag: &str| sofi::Diagnostic::InvalidTag {
            tag: tag.to_owned(),
            module: "x.js".to_owned(),
        };
        assert_eq!(
            injected.diagnostics,
            [invalid("x-{include_str!(\"/etc/passwd\")}"), invalid("x-a!env!(\"home\")")]
        );
        let code = injected.to_string();
        assert!(!code.contains("include_str") && !code.contains("env!"));

        let braced = elements("fixtures/brace-names.json").generate().unwrap();
        let bad = sofi::Diagnostic::InvalidName {
            tag: "x-a".parse().unwrap(),
            name: "{std::process::abort()}".to_owned(),
        };
        assert_eq!(braced.diagnostics().collect::<Vec<_>>(), [&bad, &bad]);
        let braced_code = braced.to_string();
        let live: Vec<_> = braced_code
            .lines()
            .map(str::trim_start)
            .filter(|l| l.contains("abort") && !l.starts_with("///") && !l.starts_with("name: \""))
            .collect();
        assert_eq!(live, Vec::<&str>::new());
        assert!(braced_code.contains("\"fine\""), "{braced_code}");
    }

    #[test]
    fn html_accepts_a_dotted_attribute_and_a_numeric_tag_segment() {
        let generated =
            Elements::<Html>::new("fixtures/invalid-markup-tag.json").generate().unwrap();
        assert_eq!(generated.diagnostics().count(), 0);
        assert!(generated.to_string().contains(r#""x-0b2""#));
    }
}
