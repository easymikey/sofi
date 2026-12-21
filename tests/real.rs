use sofi::{Cache, Diagnostic, PackageName, Pin, Pins, html::Elements};

use sofi_compile_tests::for_html as generated;

/// The pins of the packages of the cache fixture that the manifest `source`
/// depends on, each with the digest that names its directory.
fn pins(source: &str) -> Pins {
    let lion = [
        (
            "awesome-phonenumber",
            "6.0.0",
            "sha512-AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ),
        (
            "cycle-a",
            "1.0.0",
            "sha512-AgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ),
        (
            "cycle-b",
            "1.0.0",
            "sha512-AwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ),
        (
            "deeper-package",
            "1.0.0",
            "sha512-BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ),
    ];
    [lion]
        .into_iter()
        .filter(|_| source == LION)
        .flatten()
        .map(|(name, version, integrity)| pin(name, version, integrity))
        .collect()
}

fn pin(name: &str, version: &str, integrity: &str) -> (PackageName, Pin) {
    let pin = Pin { version: version.parse().unwrap(), integrity: integrity.parse().unwrap() };
    (name.parse().unwrap(), pin)
}

/// `source` with the cache and pins of the fixtures, and `package` for types.
fn elements(source: &str, package: Option<&str>) -> Elements {
    let cached = Elements::new(source).cache(Cache::new("fixtures/cache")).pins(pins(source));
    package.into_iter().fold(cached, Elements::types)
}

/// Snapshot of the generated code of a fixture.
fn assert_generated(name: &str, source: &str, package: Option<&str>) {
    let elements = elements(source, package);
    let fresh = elements
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|error| error.to_string());
    insta::assert_snapshot!(name, fresh);
}

/// Snapshot of the `Unresolved` diagnostics of a fixture: the attributes and
/// properties whose types sofi does not model.
fn assert_unresolved(name: &str, source: &str, package: Option<&str>) {
    let generated = elements(source, package).generate().unwrap();
    let report = generated
        .diagnostics()
        .filter(|diagnostic| matches!(diagnostic, Diagnostic::Unresolved { .. }))
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!(format!("unresolved_{name}"), report);
}

const LION: &str = "fixtures/lion-0.26.0.json";
const LION_PACKAGE: Option<&str> = Some("fixtures/lion/dist-types");
const WEBAWESOME: &str = "fixtures/webawesome-3.14.0.json";
const WEBAWESOME_PACKAGE: Option<&str> = Some("fixtures/webawesome");

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::real::*;

    #[rstest]
    #[case::lion("lion", LION, LION_PACKAGE)]
    #[case::material_web("material_web", "fixtures/material-web-2.5.0.json", None)]
    #[case::shoelace("shoelace", "fixtures/shoelace-2.20.1.json", None)]
    #[case::webawesome("webawesome", WEBAWESOME, WEBAWESOME_PACKAGE)]
    fn generated_snapshot(#[case] name: &str, #[case] source: &str, #[case] package: Option<&str>) {
        assert_generated(name, source, package);
    }

    #[rstest]
    #[case::lion("lion", LION, LION_PACKAGE)]
    #[case::material_web("material_web", "fixtures/material-web-2.5.0.json", None)]
    #[case::shoelace("shoelace", "fixtures/shoelace-2.20.1.json", None)]
    #[case::webawesome("webawesome", WEBAWESOME, WEBAWESOME_PACKAGE)]
    fn unresolved_snapshot(
        #[case] name: &str,
        #[case] source: &str,
        #[case] package: Option<&str>,
    ) {
        assert_unresolved(name, source, package);
    }

    #[rstest]
    #[case::default(generated::shoelace::SlButton::default(), "<sl-button></sl-button>")]
    #[case::href_leaves_rel_to_the_element(
        generated::shoelace::SlButton::new().href("/a"),
        r#"<sl-button href="/a"></sl-button>"#
    )]
    #[case::global_attributes_follow_own_ones(
        generated::shoelace::SlButton::new()
            .href("/a")
            .id("go")
            .class("big \"x\"")
            .hidden(true)
            .aria("label", "Go")
            .data("x", "1<2")
            .extra("hx-get", "/b"),
        r#"<sl-button href="/a" id="go" class="big &quot;x&quot;" hidden aria-label="Go" data-x="1&lt;2" hx-get="/b"></sl-button>"#
    )]
    fn button_renders(#[case] button: generated::shoelace::SlButton, #[case] expected: &str) {
        assert_eq!(button.to_string(), expected);
    }

    #[test]
    fn script_tags_pull_in_dependencies() {
        use generated::shoelace::{Tag, module_imports, script_tags};
        assert_eq!(
            module_imports(&[Tag::SlDialog, Tag::SlDialog]),
            [
                "components/dialog/dialog.js",
                "components/icon-button/icon-button.js",
                "components/icon/icon.js",
            ]
        );
        assert_eq!(
            script_tags(&[Tag::SlIcon]),
            r#"<script type="module">import "components/icon/icon.js";</script>"#
        );
    }

    #[test]
    fn style_builder_sets_custom_properties_in_call_order() {
        use generated::shoelace::{SlProgressBar, SlProgressBarStyle};
        let style = SlProgressBarStyle::new().track_color("red").height("8px");
        assert_eq!(style.to_string(), "--track-color: red; --height: 8px;");
        let bar = SlProgressBar::new().style(style);
        assert_eq!(
            bar.to_string(),
            r#"<sl-progress-bar style="--track-color: red; --height: 8px;"></sl-progress-bar>"#
        );
    }

    #[test]
    fn style_builder_replaces_a_repeated_property() {
        use generated::shoelace::SlProgressBarStyle;
        let style = SlProgressBarStyle::new().height("1px").track_color("red").height("2px");
        assert_eq!(style.to_string(), "--track-color: red; --height: 2px;");
    }

    #[test]
    fn style_setter_takes_text_too() {
        use generated::shoelace::SlProgressBar;
        assert_eq!(
            SlProgressBar::new().style("color: red").to_string(),
            r#"<sl-progress-bar style="color: red"></sl-progress-bar>"#
        );
    }

    #[test]
    fn part_selector() {
        use generated::shoelace::{SlButtonEvent, SlButtonPart};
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
        use generated::shoelace::SlProgressBarStyle;
        let style = SlProgressBarStyle::new().track_color(bad).height("8px");
        assert_eq!(style.to_string(), "--height: 8px;");
    }
}
