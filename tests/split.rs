#[cfg(feature = "dioxus")]
#[cfg(test)]
mod tests {
    use sofi::dioxus::Elements;

    #[test]
    fn eventless_component_leaves_listener_helpers_and_parent_import_disabled() {
        let generated =
            sofi::dioxus::Codegen::features("elements", Elements::new("fixtures/diff-old.json"))
                .output()
                .unwrap();
        let shared = &generated.files[std::path::Path::new("elements/mod.rs")];
        let members = shared
            .lines()
            // Both the in-memory printer and rustfmt preserve these doc attributes.
            .filter(|line| !line.trim_start().starts_with("///"))
            .filter(|line| !line.trim_start().starts_with("#[doc = "))
            .collect::<Vec<_>>()
            .join("\n");
        let button = r#"#[cfg(any(feature = "x-button"))]"#;
        let both = r#"#[cfg(any(feature = "x-button", feature = "x-old"))]"#;
        assert!(members.contains(&format!("{button}\n    use super::*;")));
        assert!(members.contains(&format!("{button}\n    type Listeners =")));
        assert!(members.contains(&format!("{button}\n    fn use_listeners(")));
        assert!(members.contains(&format!("{button}\n    fn listen(")));
        assert!(members.contains(&format!("{both}\n    use dioxus::prelude::*;")));
    }

    #[test]
    fn accepts_a_dotted_attribute_and_a_numeric_tag_segment() {
        let generated = Elements::new("fixtures/invalid-markup-tag.json").generate().unwrap();
        assert_eq!(generated.diagnostics().count(), 0);
        assert!(generated.to_string().contains(r#"const TAG_NAME: &str = "x-0b2""#));
    }
}

#[cfg(feature = "leptos")]
#[cfg(test)]
mod client_refs {
    use std::path::Path;

    use sofi::leptos::{Codegen, Elements};
    use sofi_test_common::fixture;

    #[test]
    fn a_body_placeholder_in_the_manifest_name_stays_in_the_banner() {
        let dir = tempfile::tempdir().unwrap();
        let name = "{ __sofi_body_SlButton_view }.json";
        let manifest = dir.path().join(name);
        fixture::write(&manifest, include_str!("fixtures/button.json")).unwrap();
        let output = Codegen::modules("elements", Elements::new(manifest)).output().unwrap();
        let shared = &output.files[Path::new("elements/mod.rs")];
        assert!(shared.lines().next().unwrap().contains(name));
        syn::parse_file(shared).unwrap();
    }

    #[test]
    fn parent_import_follows_emitted_types_and_helpers() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("custom-elements.json");
        fixture::write(
            &manifest,
            r#"{"modules":[{"path":"elements.js","declarations":[
            {"name":"XButton","customElement":true,"tagName":"x-button","attributes":[
                {"name":"onclick","type":{"text":"number"}},
                {"name":"flags","type":{"text":"boolean[]"}}]},
            {"name":"XCount","customElement":true,"tagName":"x-count","attributes":[
                {"name":"count","type":{"text":"number"}}]},
            {"name":"XMode","customElement":true,"tagName":"x-mode","attributes":[
                {"name":"mode","type":{"text":"'active' | 'idle'"}}]}
        ]}]}"#,
        )
        .unwrap();
        let button =
            Elements::new(&manifest).only(["x-button".parse().unwrap()]).generate().unwrap();
        assert!(!button.to_string().contains("use super::*;"));
        let features = Codegen::features("elements", Elements::new(manifest)).output().unwrap();
        let shared = &features.files[Path::new("elements/mod.rs")];
        assert!(shared.contains(
            "#[cfg(any(feature = \"x-count\", feature = \"x-mode\"))]\n    use super::*;"
        ));
    }

    #[test]
    fn only_the_numeric_component_enables_its_shared_formatter() {
        let elements = Elements::new("fixtures/diff-old.json");
        let output = Codegen::features("elements", elements).output().unwrap();
        let shared = &output.files[Path::new("elements/mod.rs")];
        assert!(
            shared.contains(
                "#[cfg(any(feature = \"x-button\"))]\n#[allow(dead_code)]\nfn js_number("
            )
        );
    }

    #[test]
    fn each_element_feature_exports_its_allocated_handle() {
        let elements = Elements::new("fixtures/ref-collision.json");
        let output = Codegen::features("elements", elements).output().unwrap();
        let widget =
            output.files.get(Path::new("elements/x_widget.rs")).ok_or("no widget module").unwrap();
        let other = output
            .files
            .get(Path::new("elements/x_widget_ref.rs"))
            .ok_or("no widget-ref module")
            .unwrap();
        assert!(widget.contains("pub struct XWidgetRef2(web_sys::Element)"));
        assert!(other.contains("pub struct XWidgetRefRef(web_sys::Element)"));
        assert_eq!(output.features.get("x-widget"), Some(&Vec::new()));
        assert_eq!(output.features.get("x-widget-ref"), Some(&Vec::new()));
    }

    #[rstest::rstest]
    #[case::full_manifest(
        None,
        "#[cfg(any(feature = \"x-input\", feature = \"x-plain\"))]\n    fn mounted_ref<",
        Some("#[cfg(any(feature = \"x-input\"))]\n    fn write_value(")
    )]
    #[case::non_binding_selection(
        Some("x-plain"),
        "#[cfg(any(feature = \"x-plain\"))]\n    fn mounted_ref<",
        None
    )]
    fn component_support_helpers_gate_only_using_features(
        #[case] only_tag: Option<&'static str>,
        #[case] expected_mounted_ref: &'static str,
        #[case] expected_write_value: Option<&'static str>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("custom-elements.json");
        fixture::write(
            &manifest,
            r#"{"modules":[{"path":"elements.js","declarations":[
            {"name":"XInput","customElement":true,"tagName":"x-input",
                "members":[{"kind":"field","name":"value","type":{"text":"string"}}],
                "events":[{"name":"x-change"}]},
            {"name":"XPlain","customElement":true,"tagName":"x-plain","attributes":[
                {"name":"label","type":{"text":"string"}}]}
        ]}]}"#,
        )
        .unwrap();
        let elements = match only_tag {
            Some(tag) => Elements::new(&manifest).only([tag.parse().unwrap()]),
            None => Elements::new(&manifest),
        };
        let output = Codegen::features("elements", elements).output().unwrap();
        let shared = &output.files[Path::new("elements/mod.rs")];
        assert!(shared.contains(expected_mounted_ref));
        match expected_write_value {
            Some(gate) => assert!(shared.contains(gate)),
            None => assert!(!shared.contains("fn write_value(")),
        }
    }
}
