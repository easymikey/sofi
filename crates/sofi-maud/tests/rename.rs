//! Renamed tags: maud renders the new tag.

use generated_maud::button_acme;

#[test]
fn maud_renders_the_new_tag() {
    let markup = maud::html! { (button_acme::SlButton::default()) };
    assert_eq!(markup.into_string(), "<acme-button></acme-button>");
}
