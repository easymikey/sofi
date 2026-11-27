#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi::{CodegenOutput, Errors};

    type Dioxus = fn(&'static str, sofi::dioxus::Elements) -> sofi::dioxus::Codegen;
    type Leptos = fn(&'static str, sofi::leptos::Elements) -> sofi::leptos::Codegen;

    fn dioxus(layout: Dioxus) -> Result<CodegenOutput, Errors> {
        layout("elements", sofi::dioxus::Elements::new("fixtures/button.json")).output()
    }

    fn leptos(layout: Leptos) -> Result<CodegenOutput, Errors> {
        layout("elements", sofi::leptos::Elements::new("fixtures/button.json")).output()
    }

    #[rstest]
    #[case::file(sofi::dioxus::Codegen::file)]
    #[case::modules(sofi::dioxus::Codegen::modules)]
    #[case::features(sofi::dioxus::Codegen::features)]
    fn dioxus_generates_in_every_layout(#[case] layout: Dioxus) {
        dioxus(layout).unwrap();
    }

    #[rstest]
    #[case::file(sofi::leptos::Codegen::file)]
    #[case::modules(sofi::leptos::Codegen::modules)]
    #[case::features(sofi::leptos::Codegen::features)]
    fn leptos_generates_in_every_layout(#[case] layout: Leptos) {
        leptos(layout).unwrap();
    }

    #[rstest]
    #[case::dioxus(dioxus(sofi::dioxus::Codegen::features))]
    #[case::leptos(leptos(sofi::leptos::Codegen::features))]
    fn each_component_is_behind_its_tag(#[case] output: Result<CodegenOutput, Errors>) {
        let mod_rs = output
            .unwrap()
            .files
            .get(std::path::Path::new("elements/mod.rs"))
            .cloned()
            .unwrap_or_default();
        assert!(mod_rs.contains("#[cfg(feature = \"sl-button\")]"), "{mod_rs}");
        assert!(mod_rs.contains("pub fn SlButton("), "{mod_rs}");
        assert!(
            mod_rs.contains("#[cfg(any(feature = \"sl-button\"))]\n    use super::*;"),
            "{mod_rs}"
        );
    }

    #[rstest]
    #[case::leptos(binding_source::<sofi::leptos::Leptos>)]
    #[case::dioxus(binding_source::<sofi::dioxus::Dioxus>)]
    fn bindings_require_writable_values_and_matching_events(
        #[case] generate: fn(&std::path::Path) -> String,
    ) {
        let fixture = tempfile::tempdir().unwrap();
        let manifest = fixture.path().join("custom-elements.json");
        std::fs::write(&manifest, r#"{"modules":[{"path":"kit.js","declarations":[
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

    fn binding_source<B: sofi::Backend + Default>(manifest: &std::path::Path) -> String {
        sofi::Elements::<B>::new(manifest).generate().unwrap().to_string()
    }

    #[rstest]
    #[case::leptos(binding_source::<sofi::leptos::Leptos>)]
    #[case::dioxus(binding_source::<sofi::dioxus::Dioxus>)]
    fn readonly_value_keeps_the_change_callback(
        #[case] generate: fn(&std::path::Path) -> String,
        #[values(true, false)] readonly: bool,
        #[values(true, false)] reflected: bool,
    ) {
        let fixture = tempfile::tempdir().unwrap();
        let manifest = fixture.path().join("custom-elements.json");
        let cem = serde_json::json!({"modules": [{"path": "field.js", "declarations": [{
            "name": "Field", "customElement": true, "tagName": "x-field",
            "attributes": [{"name": "value", "type": {"text": "string"}}],
            "members": [{"kind": "field", "name": "value", "type": {"text": "string"},
                "attribute": reflected.then_some("value"), "readonly": readonly}],
            "events": [{"name": "change"}]
        }]}]});
        std::fs::write(&manifest, cem.to_string()).unwrap();
        let source = generate(&manifest);
        assert_eq!(source.contains("bind_value: Option<"), !readonly);
        assert!(source.contains("on_change: Option<"));
        assert!(reflected || source.contains("pub fn value(&self) -> Result<String,"));
    }
}
