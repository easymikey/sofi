/// The shoelace fixture as a module directory using `layout`.
fn shoelace_output(
    layout: fn(&'static str, sofi::maud::Elements) -> sofi::maud::Codegen,
) -> Result<sofi::CodegenOutput, sofi::Errors> {
    layout("elements", sofi::maud::Elements::new("fixtures/shoelace-2.20.1.json")).output()
}

/// The text of the file at `name`, if any.
fn planned_file<'a>(output: &'a sofi::CodegenOutput, name: &str) -> Option<&'a str> {
    output.files.get(std::path::Path::new(name)).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use sofi_compile_tests::for_maud::shoelace_split;

    use crate::maud_split::{planned_file, shoelace_output};

    #[test]
    fn split_module_renders_like_one_file() {
        let button = shoelace_split::SlButton::default().to_string();
        assert!(button.starts_with("<sl-button"), "{button}");
        assert!(
            shoelace_split::script_tags(&[shoelace_split::Tag::SlDialog]).contains("icon-button")
        );
    }

    #[test]
    fn element_types_go_to_the_element_file() {
        let output = shoelace_output(sofi::maud::Codegen::modules).unwrap();
        let button =
            planned_file(&output, "elements/sl_button.rs").ok_or("no sl_button.rs").unwrap();
        assert!(button.contains("pub enum SlButtonVariant"), "{button}");
        let mod_rs = planned_file(&output, "elements/mod.rs").ok_or("no mod.rs").unwrap();
        assert!(mod_rs.contains("pub mod sl_button;"), "{mod_rs}");
        assert!(!mod_rs.contains("pub enum SlButtonVariant"), "{mod_rs}");
        assert!(output.features.is_empty());
    }

    #[test]
    fn re_exports_and_modules_silence_unused_warnings() {
        let output = shoelace_output(sofi::maud::Codegen::modules).unwrap();
        let mod_rs = planned_file(&output, "elements/mod.rs").ok_or("no mod.rs").unwrap();
        assert!(mod_rs.contains("#[allow(unused_imports)]\npub use sl_button::"), "{mod_rs}");
        assert!(mod_rs.contains("#[allow(dead_code)]\npub mod sl_button;"), "{mod_rs}");
        assert!(!mod_rs.contains("#![allow("), "{mod_rs}");
    }

    #[test]
    fn features_gate_modules_and_follow_dependencies() {
        let output = shoelace_output(sofi::maud::Codegen::features).unwrap();
        let mod_rs = planned_file(&output, "elements/mod.rs").ok_or("no mod.rs").unwrap();
        assert!(
            mod_rs.contains(
                "#[cfg(feature = \"sl-button\")]\n#[allow(dead_code)]\npub mod sl_button;"
            ),
            "{mod_rs}"
        );
        assert!(
            mod_rs.contains(
                "#[cfg(feature = \"sl-button\")]\n#[allow(unused_imports)]\npub use sl_button::"
            ),
            "{mod_rs}"
        );
        assert!(mod_rs.contains("pub enum Tag"), "{mod_rs}");
        assert_eq!(
            output.features.get("sl-dialog").map(Vec::as_slice),
            Some(["sl-icon-button".to_owned()].as_slice())
        );
    }
}
