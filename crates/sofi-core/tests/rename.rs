#![expect(
    missing_docs,
    reason = "the included generated module carries only upstream docs"
)]
//! Renamed tags: emitted tag text changes, Rust names stay.

#[path = "generated/maud/button_acme.rs"] pub mod button_acme;

const BUTTON: &str = include_str!("fixtures/button.json");

/// The generated code, else the error text.
fn renamed(to: &str, suffix: &str) -> String {
    let options = sofi_core::Options {
        tag_prefix_from: "sl-",
        tag_prefix_to: to,
        tag_suffix: suffix,
        ..sofi_core::Options::default()
    };
    sofi_core::generate_with(BUTTON, "button.json", &options)
        .map_or_else(|error| error.to_string(), |generated| generated.code)
}

#[test]
fn core_emits_the_new_tag_under_the_old_name() {
    let code = renamed("acme-", "");
    assert!(code.contains("pub struct SlButton"), "{code}");
    assert!(code.contains("<acme-button"), "{code}");
    assert!(!code.contains("<sl-button"), "{code}");
    assert!(renamed("acme-", "-v2").contains("<acme-button-v2"));
}

#[test]
fn invalid_renamed_tag_is_an_error_naming_it() {
    for (to, tag) in [("Acme-", "<Acme-button>"), ("", "<button>")] {
        let error = renamed(to, "");
        assert!(
            error.starts_with(&format!("renamed tag {tag} is not")),
            "{error}"
        );
    }
}

#[test]
fn maud_renders_the_new_tag() {
    let markup = maud::html! { (button_acme::SlButton::default()) };
    assert_eq!(markup.into_string(), "<acme-button></acme-button>");
}
