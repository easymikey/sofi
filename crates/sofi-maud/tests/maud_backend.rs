#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! The maud backend: checked-in files are current, compile against `maud`
//! and render without double escaping.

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

/// The maud-backend code for the sofi-core fixture `name`, else the error
/// text; the header names the path as these tests reach it.
fn code(name: &str) -> String {
    sofi_maud::Elements::new(format!("../sofi-core/tests/fixtures/{name}.json"))
        .generate()
        .map_or_else(
            |errors| errors.to_string(),
            |generated| generated.to_string(),
        )
}

#[test]
fn checked_in_files_are_current() {
    let stale: Vec<&str> = FIXTURES
        .into_iter()
        .filter(|(name, checked_in)| {
            code(name)
                != checked_in.replacen(
                    "from tests/fixtures/",
                    "from ../sofi-core/tests/fixtures/",
                    1,
                )
        })
        .map(|(name, _)| name)
        .collect();
    assert!(stale.is_empty(), "stale generated files: {stale:?}");
}

#[test]
fn generating_twice_gives_equal_text() {
    let unequal: Vec<&str> = FIXTURES
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| code(name) != code(name))
        .collect();
    assert!(unequal.is_empty(), "nondeterministic: {unequal:?}");
}

#[test]
fn names_itself_maud() {
    assert_eq!(<sofi_maud::Maud as sofi_core::Backend>::NAME, "maud");
    let diagnostic = sofi_core::Diagnostic::Unsupported {
        backend: <sofi_maud::Maud as sofi_core::Backend>::NAME,
        tag: "x-\"c".to_owned(),
        what: sofi_core::port::Unsupported::Tag,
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
fn setters_build_an_element_inside_html_macro() {
    let markup = maud::html! { form { (SlButton::new().variant(SlButtonVariant::Danger).children(maud::html! { "Delete" })) } };
    let from_option = SlButton {
        label: Some("Go".to_owned()),
        ..SlButton::new().disabled(true)
    };
    assert_eq!(
        markup.into_string(),
        "<form><sl-button variant=\"danger\">Delete</sl-button></form>"
    );
    assert_eq!(
        maud::html! { (from_option) }.into_string(),
        "<sl-button label=\"Go\" disabled></sl-button>"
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
