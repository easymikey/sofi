#![expect(
    missing_docs,
    clippy::panic,
    reason = "the included generated module carries only upstream docs; a failed setup should fail the test"
)]
//! Split output: `mod.rs` plus a file per element, optionally behind features.

#[expect(dead_code, reason = "split tests need the whole output")] mod common;

#[expect(
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "generated code allows its unused macro; docs come from upstream manifests; element shapes come from upstream APIs"
)]
#[path = "generated/shoelace_split/mod.rs"]
pub mod shoelace_split;

/// What a dry run of `plan` into a fresh directory would do.
fn effects(plan: &sofi_maud::Plan) -> Vec<sofi_core::Effect> {
    let root =
        std::env::temp_dir().join(format!("sofi-maud-split-{}", std::process::id()));
    plan.check(&root)
        .unwrap_or_else(|errors| panic!("{errors}"))
}

/// The shoelace fixture as a module directory of `shape`.
fn shoelace(
    shape: fn(&'static str, sofi_maud::Elements) -> sofi_maud::Plan,
) -> Vec<sofi_core::Effect> {
    effects(&shape("elements", common::core_fixture("shoelace-2.20.1")))
}

/// The text of the file written at `name`, if any.
fn written<'effects>(
    effects: &'effects [sofi_core::Effect],
    name: &str,
) -> Option<&'effects str> {
    effects.iter().find_map(|effect| match effect {
        sofi_core::Effect::Write { path, new, .. } if path.ends_with(name) => {
            Some(new.as_str())
        }
        sofi_core::Effect::Write { .. }
        | sofi_core::Effect::Remove { .. }
        | sofi_core::Effect::Keep { .. }
        | sofi_core::Effect::Warn { .. }
        | sofi_core::Effect::Features { .. } => None,
    })
}

/// The `[features]` table of `effects`, if any.
fn feature_table(effects: &[sofi_core::Effect]) -> Option<String> {
    effects.iter().find_map(|effect| match effect {
        sofi_core::Effect::Features { table, .. } => Some(table.to_string()),
        sofi_core::Effect::Write { .. }
        | sofi_core::Effect::Remove { .. }
        | sofi_core::Effect::Keep { .. }
        | sofi_core::Effect::Warn { .. } => None,
    })
}

#[test]
fn split_module_renders_like_one_file() {
    let button = shoelace_split::SlButton::default().to_string();
    assert!(button.starts_with("<sl-button"), "{button}");
    assert!(
        shoelace_split::script_tags(&[shoelace_split::Tag::SlDialog], "/")
            .contains("icon-button")
    );
}

#[test]
fn element_types_go_to_the_element_file() {
    let effects = shoelace(sofi_maud::Plan::modules);
    let button = written(&effects, "elements/sl_button.rs")
        .unwrap_or_else(|| panic!("no sl_button.rs"));
    assert!(button.contains("pub enum SlButtonVariant"), "{button}");
    let mod_rs =
        written(&effects, "elements/mod.rs").unwrap_or_else(|| panic!("no mod.rs"));
    assert!(mod_rs.contains("pub mod sl_button;"), "{mod_rs}");
    assert!(!mod_rs.contains("pub enum SlButtonVariant"), "{mod_rs}");
    assert_eq!(feature_table(&effects), None);
}

#[test]
fn re_exports_allow_unused_imports() {
    let effects = shoelace(sofi_maud::Plan::modules);
    let mod_rs =
        written(&effects, "elements/mod.rs").unwrap_or_else(|| panic!("no mod.rs"));
    assert!(
        mod_rs.contains(
            "#[allow(unused_imports, reason = \"a crate may use only some of the elements\")]\
             \npub use sl_button::"
        ),
        "{mod_rs}"
    );
}

#[test]
fn features_gate_modules_and_follow_dependencies() {
    let effects = shoelace(sofi_maud::Plan::features);
    let mod_rs =
        written(&effects, "elements/mod.rs").unwrap_or_else(|| panic!("no mod.rs"));
    assert!(
        mod_rs.contains("#[cfg(feature = \"sl-button\")]\npub mod sl_button;"),
        "{mod_rs}"
    );
    assert!(mod_rs.contains("pub enum Tag"), "{mod_rs}");
    let table = feature_table(&effects).unwrap_or_default();
    assert!(
        table
            .lines()
            .any(|line| line == "\"sl-dialog\" = [\"sl-icon-button\"]"),
        "{table}"
    );
}
