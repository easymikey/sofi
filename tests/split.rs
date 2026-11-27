#[cfg(feature = "dioxus")]
#[cfg(test)]
mod tests {
    use sofi::{Diagnostic, Unsupported, dioxus::Elements};

    #[test]
    fn eventless_component_leaves_listener_helpers_and_parent_import_disabled() {
        let generated =
            sofi::dioxus::Codegen::features("elements", Elements::new("fixtures/diff-old.json"))
                .output()
                .unwrap();
        let shared = &generated.files[std::path::Path::new("elements/mod.rs")];
        let members = shared
            .lines()
            .filter(|line| !line.trim_start().starts_with("///"))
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
    fn invalid_tag_is_reported_and_invalid_name_is_not() {
        let generated = Elements::new("fixtures/invalid-markup-tag.json").generate().unwrap();
        let found: Vec<&Diagnostic> = generated.diagnostics().collect();
        assert_eq!(
            found,
            [&Diagnostic::Unsupported {
                backend: "dioxus",
                tag: "x-0b2".parse().unwrap(),
                what: Unsupported::Tag,
            }]
        );
    }
}

#[cfg(feature = "leptos")]
#[cfg(test)]
mod client_refs {
    use std::path::Path;

    use sofi::leptos::{Codegen, Elements};

    #[test]
    fn parent_import_follows_emitted_types_and_helpers() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("custom-elements.json");
        std::fs::write(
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
        assert!(shared.contains("#[cfg(any(feature = \"x-button\"))]\nfn js_number("));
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
}
