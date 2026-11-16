//! The maud backend: checked-in files are current, compile against `maud`
//! and render without double escaping.

use button::{SlButton, SlButtonVariant};
use generated_maud::{button, shoelace};
use rstest::rstest;

/// The maud-backend code for the sofi-codegen fixture `name`, else the error
/// text; the header names the path as these tests reach it.
fn code(name: &str) -> String {
    sofi_maud::Elements::new(format!("../sofi-codegen/tests/fixtures/{name}.json"))
        .generate()
        .map_or_else(|errors| errors.to_string(), |generated| generated.to_string())
}

#[rstest]
#[case::button("button", include_str!("generated/button.rs"))]
#[case::shoelace("shoelace-2.20.1", include_str!("generated/shoelace.rs"))]
fn checked_in_file_is_current(#[case] name: &str, #[case] checked_in: &str) {
    assert!(
        code(name)
            == checked_in.replacen(
                "from tests/fixtures/",
                "from ../sofi-codegen/tests/fixtures/",
                1,
            ),
        "stale generated file for {name}"
    );
}

#[rstest]
#[case::button("button")]
#[case::shoelace("shoelace-2.20.1")]
fn generating_twice_gives_equal_text(#[case] name: &str) {
    assert!(code(name) == code(name), "nondeterministic: {name}");
}

#[test]
fn names_itself_maud() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(<sofi_maud::Maud as sofi_codegen::Backend>::NAME, "maud");
    let diagnostic = sofi_codegen::Diagnostic::Unsupported {
        backend: <sofi_maud::Maud as sofi_codegen::Backend>::NAME,
        tag: "x-0b2".parse()?,
        what: sofi_codegen::backend::Unsupported::Tag,
    };
    assert!(diagnostic.to_string().contains("Maud"), "{diagnostic}");
    Ok(())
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
    let from_option = SlButton { label: Some("Go".to_owned()), ..SlButton::new().disabled(true) };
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
    let text =
        maud::html! { (SlButton { children: maud::html! { "<script>" }, ..Default::default() }) };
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
    assert!(sofi_codegen::obeys_name_law::<sofi_maud::Maud>());
}
