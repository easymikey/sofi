#![expect(clippy::disallowed_methods, reason = "the test sets up files on disk")]
#![expect(
    missing_docs,
    clippy::panic_in_result_fn,
    reason = "the included generated module carries only upstream docs; assertions are how a test fails"
)]
//! Split output: `mod.rs` plus a file per element, optionally behind features.

#[expect(dead_code, reason = "split tests need the whole output")] mod common;

#[expect(
    clippy::allow_attributes_without_reason,
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
#[path = "generated/shoelace_split/mod.rs"]
pub mod shoelace_split;

/// What a dry run of `plan` into a fresh directory would do.
fn effects(
    plan: &sofi_maud::Plan,
) -> Result<Vec<sofi_core::Effect>, sofi_core::Errors> {
    let root =
        std::env::temp_dir().join(format!("sofi-maud-split-{}", std::process::id()));
    plan.check(&root)
}

/// The shoelace fixture as a module directory of `shape`.
fn shoelace(
    shape: fn(&'static str, sofi_maud::Elements) -> sofi_maud::Plan,
) -> Result<Vec<sofi_core::Effect>, sofi_core::Errors> {
    effects(&shape("elements", common::core_fixture("shoelace-2.20.1")))
}

/// The text of the file written at `name`, if any.
fn written(effects: &[sofi_core::Effect], name: &str) -> Option<String> {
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
            effect
                .pointer("/new")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
}

/// The `[features]` tables of `effects`, as serialized: a list of
/// `[feature, [needs]]` pairs.
fn feature_tables(effects: &[sofi_core::Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|effect| serde_json::to_value(effect).ok())
        .filter(|effect| {
            effect.pointer("/kind").and_then(serde_json::Value::as_str)
                == Some("features")
        })
        .filter_map(|effect| effect.pointer("/table").map(ToString::to_string))
        .collect()
}

#[test]
fn split_module_renders_like_one_file() {
    let button = shoelace_split::SlButton::default().to_string();
    assert!(button.starts_with("<sl-button"), "{button}");
    assert!(
        shoelace_split::script_tags(&[shoelace_split::Tag::SlDialog])
            .contains("icon-button")
    );
}

#[test]
fn element_types_go_to_the_element_file() -> Result<(), Box<dyn std::error::Error>> {
    let effects = shoelace(sofi_maud::Plan::modules)?;
    let button = written(&effects, "elements/sl_button.rs").ok_or("no sl_button.rs")?;
    assert!(button.contains("pub enum SlButtonVariant"), "{button}");
    let mod_rs = written(&effects, "elements/mod.rs").ok_or("no mod.rs")?;
    assert!(mod_rs.contains("pub mod sl_button;"), "{mod_rs}");
    assert!(!mod_rs.contains("pub enum SlButtonVariant"), "{mod_rs}");
    assert_eq!(feature_tables(&effects), Vec::<String>::new());
    Ok(())
}

#[test]
fn re_exports_allow_unused_imports() -> Result<(), Box<dyn std::error::Error>> {
    let effects = shoelace(sofi_maud::Plan::modules)?;
    let mod_rs = written(&effects, "elements/mod.rs").ok_or("no mod.rs")?;
    assert!(
        mod_rs.contains(
            "#[allow(\n    unused_imports,\n    clippy::allow_attributes,\n    \
             reason = \"a crate may use only some of the elements\"\n)]\npub use sl_button::"
        ),
        "{mod_rs}"
    );
    Ok(())
}

#[test]
fn features_gate_modules_and_follow_dependencies()
-> Result<(), Box<dyn std::error::Error>> {
    let effects = shoelace(sofi_maud::Plan::features)?;
    let mod_rs = written(&effects, "elements/mod.rs").ok_or("no mod.rs")?;
    assert!(
        mod_rs.contains("#[cfg(feature = \"sl-button\")]\npub mod sl_button;"),
        "{mod_rs}"
    );
    assert!(mod_rs.contains("pub enum Tag"), "{mod_rs}");
    let tables = feature_tables(&effects);
    assert_eq!(tables.len(), 1, "{tables:?}");
    assert!(
        tables
            .iter()
            .any(|table| table.contains(r#"["sl-dialog",["sl-icon-button"]]"#)),
        "{tables:?}"
    );
    Ok(())
}
