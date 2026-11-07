#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! The maud backend: checked-in files are current, compile against `maud`
//! and render without double escaping.

#[path = "generated/maud/button.rs"] pub mod button;
#[expect(
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
#[path = "generated/maud/shoelace.rs"]
pub mod shoelace;

use button::{SlButton, SlButtonVariant};

/// Fixture source path, fixture JSON, checked-in maud-backend file.
const FIXTURES: [(&str, &str, &str); 2] = [
    (
        "tests/fixtures/button.json",
        include_str!("fixtures/button.json"),
        include_str!("generated/maud/button.rs"),
    ),
    (
        "tests/fixtures/shoelace-2.20.1.json",
        include_str!("fixtures/shoelace-2.20.1.json"),
        include_str!("generated/maud/shoelace.rs"),
    ),
];

#[test]
fn checked_in_files_are_current() {
    let options = sofi_core::Options {
        backend: sofi_core::Backend::Maud,
        ..sofi_core::Options::default()
    };
    for (source, json, checked_in) in FIXTURES {
        let fresh = sofi_core::generate_with(json, source, &options)
            .map_or_else(|error| error.to_string(), |generated| generated.code);
        assert!(fresh == checked_in, "{source}: generated file is stale");
    }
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
    for (_, _, checked_in) in FIXTURES {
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
