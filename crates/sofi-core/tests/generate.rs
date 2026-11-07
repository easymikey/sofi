//! Generated source for the button fixture: snapshot, freshness and rendering.

#[path = "generated/button.rs"] pub mod button;

use button::{SlButton, SlButtonType, SlButtonVariant};

const FIXTURE: &str = include_str!("fixtures/button.json");
const SOURCE: &str = "tests/fixtures/button.json";

/// The generated source, or the error text so a failure shows in the diff.
fn generated() -> String {
    sofi_core::generate(FIXTURE, SOURCE).unwrap_or_else(|error| error.to_string())
}

#[test]
fn snapshot() {
    insta::assert_snapshot!(generated());
}

#[test]
fn checked_in_file_is_current() {
    assert_eq!(generated(), include_str!("generated/button.rs"));
}

#[test]
fn renders_html() {
    let button = SlButton {
        label: "Say \"hi\" & <go>".to_owned(),
        tab_index: 2.0,
        disabled: true,
        variant: SlButtonVariant::Danger,
        href: None,
        form: Some("f1".to_owned()),
        r#type: SlButtonType::Submit,
        children: "<b>Go</b>".to_owned(),
        prefix: Some("<i slot=\"prefix\"></i>".to_owned()),
    };
    assert_eq!(
        button.to_string(),
        "<sl-button label=\"Say &quot;hi&quot; &amp; &lt;go&gt;\" tab-index=\"2\" \
         disabled variant=\"danger\" form=\"f1\" type=\"submit\"><b>Go</b><i \
         slot=\"prefix\"></i></sl-button>"
    );
    let default = SlButton::default().to_string();
    assert_eq!(
        default,
        "<sl-button label=\"\" tab-index=\"0\" variant=\"primary\" \
         type=\"button\"></sl-button>"
    );
    assert_eq!(SlButtonVariant::V2x.as_str(), "2x");
}
