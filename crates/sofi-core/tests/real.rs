#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Real component library manifests: generation, compilation and type coverage.

use sofi_core::html::Elements;

#[expect(
    clippy::cognitive_complexity,
    clippy::doc_lazy_continuation,
    clippy::doc_link_with_quotes,
    clippy::doc_markdown,
    clippy::doc_overindented_list_items,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
pub mod generated {
    #[path = "../generated/lion.rs"] pub mod lion;
    #[path = "../generated/material_web.rs"] pub mod material_web;
    #[path = "../generated/shoelace.rs"] pub mod shoelace;
    #[path = "../generated/webawesome.rs"] pub mod webawesome;
}

/// The checked-in file for a fixture equals a fresh generation.
fn assert_current(name: &str, source: &str, checked_in: &str, package: Option<&str>) {
    let elements = package
        .into_iter()
        .fold(Elements::new(source), Elements::types);
    let fresh = elements
        .generate()
        .map_or_else(|error| error.to_string(), |generated| generated.to_string());
    assert!(fresh == checked_in, "{name}: generated file is stale");
}

/// Snapshot of what the fixture's types map to.
fn assert_coverage(
    name: &str,
    json: &str,
    package: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let coverage = sofi_core::type_coverage(json, package.map(std::path::Path::new))?;
    let unknown: usize = coverage.unknown.iter().map(|(_, count)| count).sum();
    let unknown_lines = coverage
        .unknown
        .iter()
        .map(|(text, count)| format!("{count:>4}  {text}\n"))
        .collect::<Vec<_>>()
        .concat();
    let [slots, parts, css_properties, states] = coverage.style;
    let report = format!(
        "attributes: {}\nmapped: {}\nunknown: {unknown}\n\n{unknown_lines}\nproperties: {}\nmapped: {}\nhost: {}\nunknown: {}\n\nevents: {}\ndetail: {}\nhost: {}\nnone: {}\n\nslots: {slots}\nparts: {parts}\ncss properties: {css_properties}\nstates: {states}\n",
        coverage.attributes,
        coverage.attributes - unknown,
        coverage.properties,
        coverage.properties - coverage.host_properties - coverage.unknown_properties,
        coverage.host_properties,
        coverage.unknown_properties,
        coverage.events,
        coverage.detail_events,
        coverage.host_events,
        coverage.events - coverage.detail_events - coverage.host_events
    );
    insta::assert_snapshot!(format!("coverage_{name}"), report);
    Ok(())
}

const LION: &str = "tests/fixtures/lion-0.26.0.json";
const LION_PACKAGE: Option<&str> = Some("tests/fixtures/lion/dist-types");
const WEBAWESOME: &str = "tests/fixtures/webawesome-3.14.0.json";
const WEBAWESOME_PACKAGE: Option<&str> = Some("tests/fixtures/webawesome");

#[test]
fn checked_in_lion_is_current() {
    assert_current(
        "lion",
        LION,
        include_str!("generated/lion.rs"),
        LION_PACKAGE,
    );
}

#[test]
fn checked_in_material_web_is_current() {
    assert_current(
        "material_web",
        "tests/fixtures/material-web-2.5.0.json",
        include_str!("generated/material_web.rs"),
        None,
    );
}

#[test]
fn checked_in_shoelace_is_current() {
    assert_current(
        "shoelace",
        "tests/fixtures/shoelace-2.20.1.json",
        include_str!("generated/shoelace.rs"),
        None,
    );
}

#[test]
fn checked_in_webawesome_is_current() {
    assert_current(
        "webawesome",
        WEBAWESOME,
        include_str!("generated/webawesome.rs"),
        WEBAWESOME_PACKAGE,
    );
}

#[test]
fn type_coverage_lion() -> Result<(), Box<dyn std::error::Error>> {
    assert_coverage(
        "lion",
        include_str!("fixtures/lion-0.26.0.json"),
        LION_PACKAGE,
    )
}

#[test]
fn type_coverage_material_web() -> Result<(), Box<dyn std::error::Error>> {
    assert_coverage(
        "material_web",
        include_str!("fixtures/material-web-2.5.0.json"),
        None,
    )
}

#[test]
fn type_coverage_shoelace() -> Result<(), Box<dyn std::error::Error>> {
    assert_coverage(
        "shoelace",
        include_str!("fixtures/shoelace-2.20.1.json"),
        None,
    )
}

#[test]
fn type_coverage_webawesome() -> Result<(), Box<dyn std::error::Error>> {
    assert_coverage(
        "webawesome",
        include_str!("fixtures/webawesome-3.14.0.json"),
        WEBAWESOME_PACKAGE,
    )
}

#[test]
fn default_button_writes_no_attributes() {
    let button = generated::shoelace::SlButton::default();
    assert_eq!(button.to_string(), "<sl-button></sl-button>");
}

#[test]
fn href_leaves_rel_to_the_element() {
    let button = generated::shoelace::SlButton {
        href: Some("/a".to_owned()),
        ..Default::default()
    };
    assert_eq!(button.to_string(), r#"<sl-button href="/a"></sl-button>"#);
}

#[test]
fn global_attributes_follow_own_ones() {
    let button = generated::shoelace::SlButton {
        href: Some("/a".to_owned()),
        id: Some("go".to_owned()),
        class: Some("big \"x\"".to_owned()),
        hidden: true,
        aria: vec![("label".to_owned(), "Go".to_owned())],
        data: vec![("x".to_owned(), "1<2".to_owned())],
        extra: vec![("hx-get".to_owned(), "/b".to_owned())],
        ..Default::default()
    };
    assert_eq!(
        button.to_string(),
        r#"<sl-button href="/a" id="go" class="big &quot;x&quot;" hidden aria-label="Go" data-x="1&lt;2" hx-get="/b"></sl-button>"#
    );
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
        script_tags(&[Tag::SlIcon], "/a\"b"),
        r#"<script type="module" src="/a&quot;b/components/icon/icon.js"></script>"#
    );
}

#[test]
fn style_builder_sets_custom_properties_in_call_order() {
    use generated::shoelace::{SlProgressBar, SlProgressBarStyle};
    let style = SlProgressBarStyle::new().track_color("red").height("8px");
    assert_eq!(style.to_string(), "--track-color: red; --height: 8px;");
    let bar = SlProgressBar {
        style: style.into(),
        ..Default::default()
    };
    assert_eq!(
        bar.to_string(),
        r#"<sl-progress-bar style="--track-color: red; --height: 8px;"></sl-progress-bar>"#
    );
}

#[test]
fn part_selector() {
    use generated::shoelace::SlButtonPart;
    assert_eq!(
        SlButtonPart::Base.selector("sl-button"),
        "sl-button::part(base)"
    );
}

#[test]
fn style_builder_drops_values_that_would_break_out_of_the_declaration() {
    use generated::shoelace::SlProgressBarStyle;
    let dropped = |bad: &str| {
        SlProgressBarStyle::new()
            .track_color(bad)
            .height("8px")
            .to_string()
    };
    assert_eq!(dropped("red; background: url(x)"), "--height: 8px;");
    assert_eq!(dropped("red}"), "--height: 8px;");
    assert_eq!(dropped("{red"), "--height: 8px;");
    assert_eq!(dropped("red\nx"), "--height: 8px;");
}
