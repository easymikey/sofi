use sofi_compile_tests::for_maud::shoelace;

/// The maud-backend code for the fixture `name`, else the error text.
fn code(name: &str) -> String {
    crate::support::fixture_code::<sofi::maud::Maud>(name)
}

fn button(id: &str) -> shoelace::SlButton {
    shoelace::SlButton::new().id(id)
}

#[cfg(test)]
mod tests {
    use maud::PreEscaped;
    use rstest::rstest;
    use sofi_compile_tests::for_maud::{
        button::{SlButton, SlButtonVariant},
        button_acme,
        shoelace::{self, Tag, head_markup, head_tags, render_page_markup},
    };

    use crate::maud_backend::{button, code};

    #[rstest]
    #[case::button("button", "button")]
    #[case::deprecated("deprecated", "deprecated")]
    fn emits_maud_element_bindings(#[case] snapshot: &str, #[case] name: &str) {
        insta::assert_snapshot!(snapshot, code(name));
    }

    #[test]
    fn renders_renamed_element_tag() {
        let markup = maud::html! { (button_acme::SlButton::default()) };
        assert_eq!(markup.into_string(), "<acme-button></acme-button>");
    }

    #[rstest]
    #[case::button("button")]
    #[case::shoelace("shoelace-2.20.1")]
    fn generating_twice_gives_equal_text(#[case] name: &str) {
        assert!(code(name) == code(name), "nondeterministic: {name}");
    }

    #[test]
    fn renders_inside_html_macro() {
        let markup = maud::html! {
            (PreEscaped("<p>")) ("a & b") (PreEscaped("</p>"))
            (SlButton::new()
                .label("Say \"hi\" & <go>")
                .variant(SlButtonVariant::Danger)
                .children(PreEscaped("<b>Go</b>".to_owned())))
        };
        assert_eq!(
            markup.into_string(),
            "<p>a &amp; b</p><sl-button label=\"Say &quot;hi&quot; &amp; &lt;go&gt;\" \
             variant=\"danger\"><b>Go</b></sl-button>"
        );
    }

    #[test]
    fn setters_build_an_element_inside_html_macro() {
        let markup = maud::html! {
            (PreEscaped("<form>"))
            (SlButton::new().variant(SlButtonVariant::Danger).children(maud::html! { ("Delete") }))
            (PreEscaped("</form>"))
        };
        let chained = SlButton::new().label("Go").disabled(true);
        assert_eq!(
            markup.into_string(),
            "<form><sl-button variant=\"danger\">Delete</sl-button></form>"
        );
        assert_eq!(
            maud::html! { (chained) }.into_string(),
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
        let text = maud::html! { (SlButton::new().children(maud::html! { ("<script>") })) };
        assert_eq!(text.into_string(), "<sl-button>&lt;script&gt;</sl-button>");
        let raw = maud::html! {
            (SlButton::new().children(PreEscaped("<b>Go</b>".to_owned())))
        };
        assert_eq!(raw.into_string(), "<sl-button><b>Go</b></sl-button>");
    }

    #[test]
    fn renders_renderable_children_and_named_slot_markup() {
        let rich = maud::html! { (PreEscaped("<span>rich</span>")) };
        let nested = SlButton::new().label("inner");
        let card =
            shoelace::SlCard::new().children("plain & <escaped>").footer_markup("slot & <text>");
        assert_eq!(
            maud::html! { (card) }.into_string(),
            r#"<sl-card>plain &amp; &lt;escaped&gt;<span slot="footer" style="display:contents">slot &amp; &lt;text&gt;</span></sl-card>"#
        );
        assert_eq!(
            maud::html! {
                (SlButton::new().children(String::from("owned & <text>")))
                (SlButton::new().children(rich))
                (SlButton::new().children(nested))
                (SlButton::new().children(PreEscaped("<b>Go</b>")))
                (SlButton::new().children(42))
                (shoelace::SlCard::new().footer_markup(maud::html! { (PreEscaped("<em>ok</em>")) }))
            }
            .into_string(),
            concat!(
                "<sl-button>owned &amp; &lt;text&gt;</sl-button>",
                "<sl-button><span>rich</span></sl-button>",
                "<sl-button><sl-button label=\"inner\"></sl-button></sl-button>",
                "<sl-button><b>Go</b></sl-button>",
                "<sl-button>42</sl-button>",
                "<sl-card><span slot=\"footer\" style=\"display:contents\"><em>ok</em></span></sl-card>",
            )
        );
    }

    #[test]
    fn named_slot_markup_keeps_its_span() {
        let card = shoelace::SlCard::new().footer_markup(maud::html! { ("Total") });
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

    #[rstest]
    #[case::one("one", shoelace::SlCard::new().footer(button("a")))]
    #[case::array("array", shoelace::SlCard::new().footer([button("a"), button("b")]))]
    #[case::vec("vec", shoelace::SlCard::new().footer(vec![button("a"), button("b")]))]
    #[case::last_call_wins("last_call_wins", shoelace::SlCard::new().footer([button("a")]).footer(button("b")))]
    fn a_named_slot_takes_one_element_or_several(
        #[case] name: &str,
        #[case] card: shoelace::SlCard,
    ) {
        insta::assert_snapshot!(name, maud::html! { (card) }.into_string());
    }

    #[rstest]
    #[case::vec(shoelace::SlCard::new().footer(Vec::<shoelace::SlButton>::new()))]
    #[case::array(shoelace::SlCard::new().footer(<[shoelace::SlButton; 0]>::default()))]
    fn no_elements_leave_the_named_slot_unset(#[case] card: shoelace::SlCard) {
        assert_eq!(maud::html! { (card) }.into_string(), "<sl-card></sl-card>");
    }

    #[rstest]
    #[case::one(shoelace::SlCard::new().footer(button("a").slot("x")))]
    #[case::same_name(shoelace::SlCard::new().footer(button("a").slot("footer")))]
    #[case::array(shoelace::SlCard::new().footer([button("a").slot("x")]))]
    #[case::vec(shoelace::SlCard::new().footer(vec![button("a").slot("x")]))]
    fn the_typed_slot_replaces_the_slot_an_element_already_has(#[case] card: shoelace::SlCard) {
        assert_eq!(
            maud::html! { (card) }.into_string(),
            r#"<sl-card><sl-button slot="footer" id="a"></sl-button></sl-card>"#
        );
    }

    #[test]
    fn head_markup_and_render_page_markup_wrap_rendered_page_head() {
        assert_eq!(head_markup(&[Tag::SlButton]).into_string(), head_tags(&[Tag::SlButton]),);
        let render_card = || maud::html! { (shoelace::SlCard::new().footer(button("go"))) };
        let (body, head) = render_page_markup(render_card);
        assert_eq!(
            body.into_string(),
            r#"<sl-card><sl-button slot="footer" id="go"></sl-button></sl-card>"#,
        );
        assert_eq!(head.into_string(), head_tags(&[Tag::SlButton, Tag::SlCard]));
    }
}
