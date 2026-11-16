//! Split output: `mod.rs` plus a file per element, optionally behind features.

use sofi_compile_tests::for_maud::shoelace_split;

/// What a dry run of `plan` into a fresh directory would do.
fn effects(plan: &sofi::maud::Codegen) -> Result<Vec<sofi::Effect>, sofi::Errors> {
    let root = std::env::temp_dir().join(format!("maud-split-{}", std::process::id()));
    plan.check(&root)
}

/// The shoelace fixture as a module directory of `shape`.
fn shoelace(
    shape: fn(&'static str, sofi::maud::Elements) -> sofi::maud::Codegen,
) -> Result<Vec<sofi::Effect>, sofi::Errors> {
    effects(&shape("elements", sofi::maud::Elements::new("tests/fixtures/shoelace-2.20.1.json")))
}

/// The text of the file written at `name`, if any.
fn written(effects: &[sofi::Effect], name: &str) -> Option<String> {
    effects
        .iter()
        .filter_map(|effect| serde_json::to_value(effect).ok())
        .find(|effect| {
            effect.pointer("/kind").and_then(serde_json::Value::as_str) == Some("write")
                && effect
                    .pointer("/path")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|path| path.ends_with(name))
        })
        .and_then(|effect| {
            effect.pointer("/new").and_then(serde_json::Value::as_str).map(str::to_owned)
        })
}

/// The `[features]` tables of `effects`, as serialized: a list of
/// `[feature, [needs]]` pairs.
fn feature_tables(effects: &[sofi::Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|effect| serde_json::to_value(effect).ok())
        .filter(|effect| {
            effect.pointer("/kind").and_then(serde_json::Value::as_str) == Some("features")
        })
        .filter_map(|effect| effect.pointer("/table").map(ToString::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let effects = shoelace(sofi::maud::Codegen::modules).unwrap();
        let button = written(&effects, "elements/sl_button.rs").ok_or("no sl_button.rs").unwrap();
        assert!(button.contains("pub enum SlButtonVariant"), "{button}");
        let mod_rs = written(&effects, "elements/mod.rs").ok_or("no mod.rs").unwrap();
        assert!(mod_rs.contains("pub mod sl_button;"), "{mod_rs}");
        assert!(!mod_rs.contains("pub enum SlButtonVariant"), "{mod_rs}");
        assert_eq!(feature_tables(&effects), Vec::<String>::new());
    }

    #[test]
    fn re_exports_carry_no_attribute() {
        let effects = shoelace(sofi::maud::Codegen::modules).unwrap();
        let mod_rs = written(&effects, "elements/mod.rs").ok_or("no mod.rs").unwrap();
        assert!(mod_rs.contains("\npub use sl_button::"), "{mod_rs}");
        assert!(!mod_rs.contains("#[allow("), "{mod_rs}");
    }

    #[test]
    fn features_gate_modules_and_follow_dependencies() {
        let effects = shoelace(sofi::maud::Codegen::features).unwrap();
        let mod_rs = written(&effects, "elements/mod.rs").ok_or("no mod.rs").unwrap();
        assert!(mod_rs.contains("#[cfg(feature = \"sl-button\")]\npub mod sl_button;"), "{mod_rs}");
        assert!(mod_rs.contains("pub enum Tag"), "{mod_rs}");
        let tables = feature_tables(&effects);
        assert_eq!(tables.len(), 1, "{tables:?}");
        assert!(
            tables.iter().any(|table| table.contains(r#"["sl-dialog",["sl-icon-button"]]"#)),
            "{tables:?}"
        );
    }
}
