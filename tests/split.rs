#[cfg(feature = "dioxus")]
#[cfg(test)]
mod tests {
    use sofi::{Diagnostic, Unsupported, dioxus::Elements};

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
