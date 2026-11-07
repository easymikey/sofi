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
    SlButton {
        variant: Some(SlButtonVariant::Primary),
        disabled: true,
        children: "Save".into(),
        ..Default::default()
    }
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
