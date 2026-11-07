#[expect(
    clippy::cognitive_complexity,
    clippy::doc_markdown,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
#[rustfmt::skip]
#[path = "../generated/maud/shoelace.rs"]
pub mod shoelace;

use shoelace::{SlButton, SlButtonVariant};

fn ready() -> maud::Markup {
    maud::html! {
        p { "Ready?" }
        (SlButton {
            variant: Some(SlButtonVariant::Danger),
            children: maud::html! { "Go" },
            ..Default::default()
        })
    }
}

#[test]
fn renders_the_markup() {
    let html = ready().into_string();
    assert_eq!(
        html,
        r#"<p>Ready?</p><sl-button variant="danger">Go</sl-button>"#
    );
}
