#[expect(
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
        variant: SlButtonVariant::Primary,
        disabled: true,
        children: "Save".to_owned(),
        ..Default::default()
    }
    .to_string()
    // <sl-button title="" variant="primary" ... disabled ...>Save</sl-button>
}

#[test]
fn renders_the_button() {
    let html = save_button();
    assert!(
        html.starts_with(
            r#"<sl-button title="" variant="primary" size="small" disabled "#
        ),
        "{html}"
    );
    assert!(html.ends_with(">Save</sl-button>"), "{html}");
}
