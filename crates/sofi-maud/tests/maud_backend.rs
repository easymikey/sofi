#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! The maud backend: checked-in files are current, compile against `maud`
//! and render without double escaping.

mod common;

#[path = "generated/button.rs"] pub mod button;
#[expect(
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
#[path = "generated/shoelace.rs"]
pub mod shoelace;

use button::{SlButton, SlButtonVariant};

/// Fixture name, checked-in maud-backend file.
const FIXTURES: [(&str, &str); 2] = [
    ("button", include_str!("generated/button.rs")),
    ("shoelace-2.20.1", include_str!("generated/shoelace.rs")),
];

#[test]
fn checked_in_files_are_current() {
    let stale: Vec<&str> = FIXTURES
        .into_iter()
        .filter(|(name, checked_in)| common::fixture_code(name) != *checked_in)
        .map(|(name, _)| name)
        .collect();
    assert!(stale.is_empty(), "stale generated files: {stale:?}");
}

#[test]
fn names_itself_maud() {
    use sofi_core::Backend as _;
    assert_eq!(sofi_maud::MaudBackend.name(), "maud");
    let diagnostic = sofi_core::Diagnostic::InvalidMarkupTag {
        backend: sofi_maud::MaudBackend.name(),
        tag: "x-\"c".to_owned(),
    };
    assert!(diagnostic.to_string().contains("Maud"), "{diagnostic}");
}

#[test]
fn renders_inside_html_macro() {
    let markup = maud::html! {
        p { "a & b" }
        (SlButton {
            label: Some("Say \"hi\" & <go>".to_owned()),
            variant: Some(SlButtonVariant::Danger),
            children: maud::PreEscaped("<b>Go</b>".to_owned()),
            ..Default::default()
        })
    };
    assert_eq!(
        markup.into_string(),
        "<p>a &amp; b</p><sl-button label=\"Say &quot;hi&quot; &amp; &lt;go&gt;\" \
         variant=\"danger\"><b>Go</b></sl-button>"
    );
}

#[test]
fn render_to_ignores_the_write_result_plainly() {
    for (_, checked_in) in FIXTURES {
        assert!(!checked_in.contains("is_err() {}"));
        assert!(checked_in.contains("buf.push_str(&self.to_string());"));
    }
}

#[test]
fn escapes_children_unless_pre_escaped() {
    let text = maud::html! { (SlButton { children: maud::html! { "<script>" }, ..Default::default() }) };
    assert_eq!(text.into_string(), "<sl-button>&lt;script&gt;</sl-button>");
    let raw = maud::html! {
        (SlButton { children: maud::PreEscaped("<b>Go</b>".to_owned()), ..Default::default() })
    };
    assert_eq!(raw.into_string(), "<sl-button><b>Go</b></sl-button>");
}
