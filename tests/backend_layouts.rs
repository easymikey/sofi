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
}
