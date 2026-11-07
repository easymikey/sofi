#![expect(
    missing_docs,
    clippy::panic,
    reason = "the included generated module carries only upstream docs; a failed setup should fail the test"
)]
//! Split output: `mod.rs` plus a file per element, optionally behind features.

#[expect(
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
#[path = "generated/maud/shoelace_split/mod.rs"]
pub mod shoelace_split;

const SHOELACE: &str = include_str!("fixtures/shoelace-2.20.1.json");

fn split(split: sofi_core::Split, backend: sofi_core::Backend) -> sofi_core::Generated {
    let options = sofi_core::Options {
        split,
        backend,
        ..sofi_core::Options::default()
    };
    sofi_core::generate_with(SHOELACE, "shoelace.json", &options)
        .unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn split_module_renders_like_one_file() {
    let button = shoelace_split::SlButton::default().to_string();
    assert!(button.starts_with("<sl-button"), "{button}");
    assert!(shoelace_split::script_tags(&["sl-dialog"], "/").contains("icon-button"));
}

#[test]
fn element_types_go_to_the_element_file() {
    let generated = split(sofi_core::Split::Modules, sofi_core::Backend::Maud);
    let (_, button) = generated
        .files
        .iter()
        .find(|(name, _)| name == "sl_button.rs")
        .unwrap_or_else(|| panic!("no sl_button.rs"));
    assert!(button.contains("pub enum SlButtonVariant"), "{button}");
    assert!(generated.code.contains("pub mod sl_button;"));
    assert!(!generated.code.contains("pub enum SlButtonVariant"));
    assert_eq!(generated.features, Vec::new());
}

#[test]
fn features_gate_modules_and_follow_dependencies() {
    let generated = split(sofi_core::Split::Features, sofi_core::Backend::Maud);
    assert!(
        generated
            .code
            .contains("#[cfg(feature = \"sl-button\")]\npub mod sl_button;"),
        "{}",
        generated.code
    );
    assert!(
        generated
            .code
            .contains("#[cfg(feature = \"sl-dialog\")]\n    (\"sl-dialog\""),
        "{}",
        generated.code
    );
    assert!(
        generated
            .features
            .contains(&("sl-dialog".to_owned(), vec!["sl-icon-button".to_owned()]))
    );
}

#[test]
fn client_backends_reject_split() {
    let options = sofi_core::Options {
        split: sofi_core::Split::Modules,
        backend: sofi_core::Backend::Leptos,
        ..sofi_core::Options::default()
    };
    let error = sofi_core::generate_with(SHOELACE, "shoelace.json", &options)
        .err()
        .map(|error| error.to_string());
    assert_eq!(
        error.as_deref(),
        Some("split output is not supported for the Leptos backend")
    );
}
