use sofi_compile_tests::for_maud::shoelace;

fn button(id: &str) -> shoelace::SlButton {
    shoelace::SlButton::new().id(id)
}

#[cfg(test)]
mod tests {
    use maud::PreEscaped;
    use rstest::rstest;
    use sofi::used::{SourceFile, SourceKind, UsedMentions};
    use sofi_compile_tests::for_maud::{
        button::{SlButton, SlButtonVariant},
        literal_tags::{X0b2, X12, XBox, XE, XGrinning},
        shoelace,
    };

    use crate::{maud_backend::button, support::fixture_code};

    #[rstest]
    #[case::button("button", "button")]
    #[case::deprecated("deprecated", "deprecated")]
    fn emits_maud_element_bindings(#[case] snapshot: &str, #[case] name: &str) {
        insta::assert_snapshot!(snapshot, fixture_code(name));
    }

    #[rstest]
    #[case::details("details")]
    #[case::button("button")]
    #[case::shoelace("shoelace-2.20.1")]
    fn generating_twice_gives_equal_text(#[case] name: &str) {
        assert!(fixture_code(name) == fixture_code(name), "nondeterministic: {name}");
    }

    #[rstest]
    #[case::typed_prop(SlButton::new().variant(SlButtonVariant::Primary), "sl-button")]
    #[case::binary(X0b2::new(), "x-0b2")]
    #[case::dotted(X12::new(), "x-1.2")]
    #[case::keyword(XBox::new(), "x-box")]
    #[case::decomposed_unicode(XE::new(), "x-e\u{301}")]
    #[case::emoji(XGrinning::new(), "x-\u{1f600}")]
    fn html_scan_finds_the_literal_manifest_tag(
        #[case] element: impl maud::Render,
        #[case] tag: &str,
    ) {
        let file = SourceFile { kind: SourceKind::Html, text: element.render().into_string() };
        let mentions = UsedMentions::scan(&[file]);
        assert_eq!(mentions.tags(), &[tag.to_owned()].into());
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
            r#"<sl-card><span slot="footer" style="display:contents">slot &amp; &lt;text&gt;</span>plain &amp; &lt;escaped&gt;</sl-card>"#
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

    #[test]
    fn a_named_slot_preserves_order_and_replaces_previous_content() {
        let card = shoelace::SlCard::new;
        let one = card().footer(button("a"));
        let both = card().footer([button("a"), button("b")]);
        assert_eq!(one, card().footer([button("a")]));
        assert_eq!(both, card().footer(vec![button("a"), button("b")]));
        assert_ne!(both, card().footer([button("b"), button("a")]));
        assert_ne!(both, one);
        assert_eq!(both.footer(button("a")), one);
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
}
