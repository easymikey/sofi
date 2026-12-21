#[cfg(test)]
mod tests {
    use std::path::Path;

    use rstest::rstest;
    use sofi::{Codegen, html::Elements};

    use crate::support::Layout;

    #[rstest]
    #[case::modules(Codegen::modules)]
    #[case::features(Codegen::features)]
    fn a_keyword_tag_gets_a_module_of_its_own(#[case] layout: Layout<Elements>) {
        let files =
            layout("elements", Elements::new("fixtures/keyword-tags.json")).output().unwrap().files;
        let mod_rs = &files[Path::new("elements/mod.rs")];
        assert!(mod_rs.contains("pub mod r#type;"), "{mod_rs}");
        assert!(mod_rs.contains("pub mod mod_;"), "{mod_rs}");
        assert!(mod_rs.contains("pub use r#type::Type;"), "{mod_rs}");
        assert!(files[Path::new("elements/type.rs")].contains("pub struct Type"));
        assert!(files[Path::new("elements/mod_.rs")].contains("pub struct Mod"));
    }

    #[rstest]
    #[case::modules(Codegen::modules)]
    #[case::features(Codegen::features)]
    fn colliding_module_names_are_told_apart(#[case] layout: Layout<Elements>) {
        let files = layout("elements", Elements::new("fixtures/colliding-tags.json"))
            .output()
            .unwrap()
            .files;
        let mod_rs = &files[Path::new("elements/mod.rs")];
        assert_eq!(mod_rs.matches("pub mod abc;").count(), 1, "{mod_rs}");
        assert_eq!(mod_rs.matches("pub mod abc_2;").count(), 1, "{mod_rs}");
        assert!(files[Path::new("elements/abc.rs")].contains("pub struct ABC"));
        assert!(files[Path::new("elements/abc_2.rs")].contains("pub struct Abc"));
    }
}
