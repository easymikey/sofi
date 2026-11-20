#[cfg(test)]
mod tests {
    use sofi_compile_tests::for_html::button;

    use rstest::rstest;

    use button::{
        Html, SlButton, SlButtonSize, SlButtonStep, SlButtonTarget, SlButtonType, SlButtonVariant,
    };

    /// The generated source, or the error text so a failure shows in the diff.
    fn generated() -> String {
        sofi::html::Elements::new("fixtures/button.json")
            .generate()
            .map(|generated| generated.to_string())
            .unwrap_or_else(|errors| errors.to_string())
    }

    #[test]
    fn snapshot() {
        insta::assert_snapshot!(generated());
    }

    #[test]
    fn renders_html() {
        let button = SlButton::new()
            .label("Say \"hi\" & <go>")
            .tab_index(2.0)
            .disabled(true)
            .variant(SlButtonVariant::Danger)
            .form("f1")
            .r#type(SlButtonType::Submit)
            .target(SlButtonTarget::String("a\"b".to_owned()))
            .size(SlButtonSize::V2_5)
            .step(SlButtonStep::Number(0.5))
            .children(Html::Raw("<b>Go</b>".to_owned()))
            .prefix_markup(Html::Raw("<i></i>".to_owned()));
        assert_eq!(
            button.to_string(),
            "<sl-button label=\"Say &quot;hi&quot; &amp; &lt;go&gt;\" tab-index=\"2\" \
             disabled variant=\"danger\" form=\"f1\" type=\"submit\" target=\"a&quot;b\" size=\"2.5\" \
             step=\"0.5\"><b>Go</b><span \
             slot=\"prefix\" style=\"display:contents\"><i></i></span></sl-button>"
        );
        let default = SlButton::default().to_string();
        assert_eq!(default, "<sl-button></sl-button>");
        assert_eq!(SlButtonVariant::V2x.as_str(), "2x");
        assert_eq!(SlButtonTarget::Top.to_string(), "\"top\"");
        assert_eq!(SlButtonStep::Any.to_string(), "any");
        assert_eq!(SlButtonStep::Number(3.0).to_string(), "3");
        assert_eq!(SlButtonStep::Number(1e21).to_string(), "1e+21");
        assert_eq!(SlButtonStep::Number(1e-7).to_string(), "1e-7");
        assert_eq!(SlButtonStep::Number(0.1).to_string(), "0.1");
        assert_eq!(SlButtonStep::Number(f64::NAN).to_string(), "NaN");
        assert_eq!(SlButtonStep::Number(f64::INFINITY).to_string(), "Infinity");
        assert_eq!(SlButtonStep::Number(f64::NEG_INFINITY).to_string(), "-Infinity");
    }

    #[test]
    fn escapes_children_unless_raw() {
        let text = SlButton::new().children("<script>").prefix_markup(Html::Text("'&'".to_owned()));
        assert_eq!(
            text.to_string(),
            r#"<sl-button>&lt;script&gt;<span slot="prefix" style="display:contents">&#39;&amp;&#39;</span></sl-button>"#
        );
        let raw = SlButton::new().children(Html::Raw("<b>Go</b>".to_owned()));
        assert_eq!(raw.to_string(), "<sl-button><b>Go</b></sl-button>");
    }

    #[test]
    fn named_slot_markup_keeps_its_span() {
        let button = SlButton::new().prefix_markup("Go");
        assert_eq!(
            button.to_string(),
            r#"<sl-button><span slot="prefix" style="display:contents">Go</span></sl-button>"#
        );
    }

    #[test]
    fn an_element_in_a_named_slot_carries_the_slot_itself() {
        let icon = SlButton::new().label("Go").disabled(true).id("i").aria("busy", "true");
        assert_eq!(
            SlButton::new().prefix(icon).to_string(),
            r#"<sl-button><sl-button slot="prefix" label="Go" disabled id="i" aria-busy="true"></sl-button></sl-button>"#
        );
    }

    fn icon(id: &str) -> SlButton {
        SlButton::new().id(id)
    }

    #[rstest]
    #[case::one("one", SlButton::new().prefix(icon("a")))]
    #[case::array("array", SlButton::new().prefix([icon("a"), icon("b")]))]
    #[case::vec("vec", SlButton::new().prefix(vec![icon("a"), icon("b")]))]
    #[case::last_call_wins("last_call_wins", SlButton::new().prefix([icon("a")]).prefix(icon("b")))]
    fn a_named_slot_takes_one_element_or_several(#[case] name: &str, #[case] button: SlButton) {
        insta::assert_snapshot!(name, button.to_string());
    }
}
