//! The maud backend: checked-in files are current, compile against `maud`
//! and render without double escaping.

use button::{SlButton, SlButtonVariant};
use rstest::rstest;
use sofi_compile_tests::for_maud::{button, shoelace};

/// The maud-backend code for the fixture `name`, else the error text.
fn code(name: &str) -> String {
    sofi::maud::Elements::new(format!("tests/fixtures/{name}.json"))
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|errors| errors.to_string())
}

#[cfg(test)]
mod tests {
    #![expect(clippy::disallowed_methods, reason = "maud::html! expands to String::push_str")]
    use super::*;

    #[test]
    fn generated_shoelace_snapshot() {
        insta::assert_snapshot!("shoelace", code("shoelace-2.20.1"));
    }

    /// The doctests of `sofi::maud` include this file, so it stays checked in; see
    /// `tests/fixtures/README.md` to refresh it.
    #[test]
    fn checked_in_button_is_current() {
        assert!(
            code("button") == include_str!("maud/generated/button.rs"),
            "maud/generated/button.rs is stale"
        );
    }

    #[rstest]
    #[case::button("button")]
    #[case::shoelace("shoelace-2.20.1")]
    fn generating_twice_gives_equal_text(#[case] name: &str) {
        assert!(code(name) == code(name), "nondeterministic: {name}");
    }

    #[test]
    fn names_itself_maud() {
        assert_eq!(<sofi::maud::Maud as sofi::Backend>::NAME, "maud");
        let diagnostic = sofi::Diagnostic::Unsupported {
            backend: <sofi::maud::Maud as sofi::Backend>::NAME,
            tag: "x-0b2".parse().unwrap(),
            what: sofi::backend::Unsupported::Tag,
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
        let from_option =
            SlButton { label: Some("Go".to_owned()), ..SlButton::new().disabled(true) };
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
    fn render_to_appends_the_element() {
        let mut button = String::from("<p>");
        maud::Render::render_to(&SlButton::new().disabled(true), &mut button);
        assert_eq!(button, "<p><sl-button disabled></sl-button>");
        let mut card = String::from("<p>");
        maud::Render::render_to(&shoelace::SlCard::new(), &mut card);
        assert_eq!(card, "<p><sl-card></sl-card>");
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

    #[test]
    fn named_slot_markup_keeps_its_span() {
        let card = shoelace::SlCard::new().footer_markup(maud::html! { "Total" });
        assert_eq!(
            maud::html! { (card) }.into_string(),
            r#"<sl-card><span slot="footer" style="display:contents">Total</span></sl-card>"#
        );
    }

    #[test]
    fn an_element_in_a_named_slot_carries_the_slot_itself() {
        let total = shoelace::SlButton::new().variant(shoelace::SlButtonVariant::Primary).id("pay");
        let card = shoelace::SlCard::new().footer(total);
        assert_eq!(
            maud::html! { (card) }.into_string(),
            r#"<sl-card><sl-button slot="footer" variant="primary" id="pay"></sl-button></sl-card>"#
        );
    }

    #[test]
    fn the_backend_name_obeys_the_law() {
        assert!(sofi::obeys_name_law::<sofi::maud::Maud>());
    }
}
