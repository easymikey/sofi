#[cfg(test)]
mod tests {
    use button::{
        SlButton, SlButtonSize, SlButtonStep, SlButtonTarget, SlButtonType, SlButtonVariant,
    };
    use sofi_compile_tests::for_maud::{bare, button};

    #[test]
    fn emits_bare_element_bindings() {
        let fresh = crate::support::fixture_code("bare");
        insta::assert_snapshot!("bare", fresh);
    }

    #[test]
    fn renders_bare_element_and_children() {
        assert_eq!(bare::XDivider::default().to_string(), "<x-divider></x-divider>");
        assert_eq!(
            bare::XDivider::new().children("Save").to_string(),
            "<x-divider>Save</x-divider>"
        );
    }

    #[test]
    fn streamed_slots_precede_the_inline_body_without_buffered_children() {
        use button::__SofiElement;
        let slotted = SlButton::new().prefix_markup("<icon>");
        let button = slotted.clone().children("buffered");
        let mut output = String::from("before");
        button.__sofi_append_open(&mut output);
        maud::Render::render_to(&"inline", &mut output);
        SlButton::__sofi_append_close(&mut output);
        assert_eq!(output, format!("before{}", slotted.children("inline")));
    }

    #[test]
    fn renders_typed_attributes_and_slots() {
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
            .children(maud::PreEscaped("<b>Go</b>"))
            .prefix_markup(maud::PreEscaped("<i></i>"));
        assert_eq!(
            button.to_string(),
            "<sl-button label=\"Say &quot;hi&quot; &amp; &lt;go&gt;\" tab-index=\"2\" \
             disabled variant=\"danger\" form=\"f1\" type=\"submit\" target=\"a&quot;b\" size=\"2.5\" \
             step=\"0.5\"><span \
             slot=\"prefix\" style=\"display:contents\"><i></i></span><b>Go</b></sl-button>"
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
    fn an_element_in_a_named_slot_carries_the_slot_itself() {
        let icon = SlButton::new().label("Go").disabled(true).id("i").aria("busy", "true");
        assert_eq!(
            SlButton::new().prefix(icon).to_string(),
            r#"<sl-button><sl-button slot="prefix" label="Go" disabled id="i" aria-busy="true"></sl-button></sl-button>"#
        );
    }
}
