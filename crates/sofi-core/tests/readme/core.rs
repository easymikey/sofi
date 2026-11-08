#[expect(
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
#[rustfmt::skip]
#[path = "../generated/shoelace.rs"]
pub mod shoelace;

use shoelace::{SlButton, SlButtonVariant};

fn save_button() -> String {
    SlButton::new()
        .variant(SlButtonVariant::Primary)
        .disabled(true)
        .children("Save")
        .to_string()
    // <sl-button variant="primary" disabled>Save</sl-button>
}

#[test]
fn renders_the_button() {
    let html = save_button();
    assert_eq!(
        html,
        r#"<sl-button variant="primary" disabled>Save</sl-button>"#
    );
}

/// The readme's `dead_code`-quiet include for binary crates compiles.
pub mod quiet {
    #![allow(dead_code, reason = "a binary crate uses only some elements")]
    include!("../generated/button.rs");
}

#[test]
fn quiet_include_builds_an_element() {
    assert_eq!(
        quiet::SlButton::new().to_string(),
        "<sl-button></sl-button>"
    );
}
