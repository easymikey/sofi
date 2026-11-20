#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi::{Codegen, html::Elements};

    type Shape = fn(&'static str, Elements) -> Codegen;

    fn text(codegen: &Codegen, file: &str) -> String {
        codegen.output().unwrap().files.get(std::path::Path::new(file)).cloned().unwrap_or_default()
    }

    #[rstest]
    #[case::modules(Codegen::modules)]
    #[case::features(Codegen::features)]
    fn a_keyword_tag_gets_a_module_of_its_own(#[case] shape: Shape) {
        let codegen = shape("elements", Elements::new("fixtures/keyword-tags.json"));
        let mod_rs = text(&codegen, "elements/mod.rs");
        assert!(mod_rs.contains("pub mod r#type;"), "{mod_rs}");
        assert!(mod_rs.contains("pub mod mod_;"), "{mod_rs}");
        assert!(mod_rs.contains("pub use r#type::Type;"), "{mod_rs}");
        assert!(text(&codegen, "elements/type.rs").contains("pub struct Type"));
        assert!(text(&codegen, "elements/mod_.rs").contains("pub struct Mod"));
    }

    #[rstest]
    #[case::modules(Codegen::modules)]
    #[case::features(Codegen::features)]
    fn colliding_module_names_are_told_apart(#[case] shape: Shape) {
        let codegen = shape("elements", Elements::new("fixtures/colliding-tags.json"));
        let mod_rs = text(&codegen, "elements/mod.rs");
        assert_eq!(mod_rs.matches("pub mod abc;").count(), 1, "{mod_rs}");
        assert_eq!(mod_rs.matches("pub mod abc_2;").count(), 1, "{mod_rs}");
        assert!(text(&codegen, "elements/abc.rs").contains("pub struct ABC"));
        assert!(text(&codegen, "elements/abc_2.rs").contains("pub struct Abc"));
    }
}
