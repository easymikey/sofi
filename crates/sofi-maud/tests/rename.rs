#![expect(missing_docs, reason = "the included generated module carries only upstream docs")]
//! Renamed tags: maud renders the new tag.

#[rustfmt::skip]
#[path = "generated/button_acme.rs"] pub mod button_acme;

#[test]
fn maud_renders_the_new_tag() {
    let markup = maud::html! { (button_acme::SlButton::default()) };
    assert_eq!(markup.into_string(), "<acme-button></acme-button>");
}
