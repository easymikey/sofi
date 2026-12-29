#[path = "compile/kits.rs"]
mod kits;

use sofi::{Diagnostic, GeneratedModule};

/// Snapshot of the `Unresolved` diagnostics of a fixture: the attributes and
/// properties whose types sofi does not model.
fn assert_unresolved(name: &str, generated: &GeneratedModule) {
    let report = generated
        .diagnostics()
        .filter(|diagnostic| matches!(diagnostic, Diagnostic::Unresolved { .. }))
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!(format!("unresolved_{name}"), report);
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi_compile_tests::for_maud::{
        lion::{LionInputTel, PhoneNumberFormat, RegionCode},
        material_web::{MdFocusRing, MdFocusRingEvent},
        shoelace::{SlButton, SlButtonEvent, SlButtonPart, SlProgressBar, SlProgressBarStyle},
        webawesome::{IconAnimation, WaIcon},
    };

    use crate::real::{assert_unresolved, kits};

    #[rstest]
    #[case::lion("lion", 58)]
    #[case::material_web("material_web", 54)]
    #[case::shoelace("shoelace", 58)]
    #[case::webawesome("webawesome", 73)]
    fn generated_elements_and_unresolved_types(#[case] name: &str, #[case] count: usize) {
        let generated = kits::libraries(".").unwrap()[name].generate().unwrap();
        let module = syn::parse_file(&generated.to_string()).unwrap();
        let builders = module.items.iter().filter(|item| {
            matches!(item, syn::Item::Impl(block) if block.trait_.as_ref()
                .is_some_and(|(path, _)| path.segments.last().is_some_and(|s| s.ident == "Render")))
        });
        assert_eq!(builders.count(), count);
        assert_unresolved(name, &generated);
    }

    #[test]
    fn lion_uses_local_and_pinned_phone_types() {
        assert_eq!(
            LionInputTel::new()
                .allowed_regions(vec![RegionCode::Gb, RegionCode::Nl])
                .format_strategy(PhoneNumberFormat::E164),
            LionInputTel::new()
                .attr("allowedRegions", r#"["GB","NL"]"#)
                .attr("format-strategy", "e164")
        );
    }

    #[test]
    fn material_web_preserves_the_dispatched_event_name() {
        assert_eq!(
            MdFocusRing::new().hx_trigger(MdFocusRingEvent::VisibilityChanged),
            MdFocusRing::new().attr("hx-trigger", "visibility-changed")
        );
    }

    #[test]
    fn webawesome_resolves_the_icon_animation_union() {
        assert_eq!(
            WaIcon::new().animation(IconAnimation::SpinSnap4),
            WaIcon::new().attr("animation", "spin-snap-4")
        );
    }

    #[rstest]
    #[case::default(SlButton::default(), "<sl-button></sl-button>")]
    #[case::href_leaves_rel_to_the_element(
        SlButton::new().href("/a"),
        r#"<sl-button href="/a"></sl-button>"#
    )]
    #[case::global_attributes_follow_own_ones(
        SlButton::new()
            .href("/a")
            .id("go")
            .class("big \"x\"")
            .hidden(true)
            .aria("label", "Go")
            .data("x", "1<2")
            .extra("hx-get", "/b"),
        r#"<sl-button href="/a" id="go" class="big &quot;x&quot;" hidden aria-label="Go" data-x="1&lt;2" hx-get="/b"></sl-button>"#
    )]
    fn button_renders(#[case] button: SlButton, #[case] expected: &str) {
        assert_eq!(button.to_string(), expected);
    }

    #[test]
    fn style_builder_and_setter_preserve_order_override_repeats_and_accept_text() {
        let style = SlProgressBarStyle::new().track_color("red").height("8px");
        assert_eq!(style.to_string(), "--track-color: red; --height: 8px;");
        assert_eq!(
            SlProgressBar::new().style(style).to_string(),
            r#"<sl-progress-bar style="--track-color: red; --height: 8px;"></sl-progress-bar>"#
        );

        let overridden = SlProgressBarStyle::new().height("1px").track_color("red").height("2px");
        assert_eq!(overridden.to_string(), "--track-color: red; --height: 2px;");

        assert_eq!(
            SlProgressBar::new().style("color: red").to_string(),
            r#"<sl-progress-bar style="color: red"></sl-progress-bar>"#
        );
    }

    #[test]
    fn part_selector() {
        assert_eq!(SlButtonPart::Base.selector("sl-button"), "sl-button::part(base)");
        assert_eq!(SlButtonPart::Base.to_string(), "base");
        assert_eq!(SlButtonEvent::SlFocus.to_string(), "sl-focus");
    }

    #[rstest]
    #[case::semicolon("red; background: url(x)")]
    #[case::closing_brace("red}")]
    #[case::opening_brace("{red")]
    #[case::newline("red\nx")]
    #[case::carriage_return("red\rx")]
    fn style_builder_drops_values_that_would_break_out_of_the_declaration(#[case] bad: &str) {
        let style = SlProgressBarStyle::new().track_color(bad).height("8px");
        assert_eq!(style.to_string(), "--height: 8px;");
    }
}
