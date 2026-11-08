#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Real component library manifests: generation, compilation and type coverage.

use std::fmt::Write as _;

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

/// Name, fixture source path, fixture JSON, checked-in generated file,
/// package directory with the `.d.ts` files.
const FIXTURES: [(&str, &str, &str, &str, Option<&str>); 4] = [
    (
        "lion",
        "tests/fixtures/lion-0.26.0.json",
        include_str!("fixtures/lion-0.26.0.json"),
        include_str!("generated/lion.rs"),
        Some("tests/fixtures/lion/dist-types"),
    ),
    (
        "material_web",
        "tests/fixtures/material-web-2.5.0.json",
        include_str!("fixtures/material-web-2.5.0.json"),
        include_str!("generated/material_web.rs"),
        None,
    ),
    (
        "shoelace",
        "tests/fixtures/shoelace-2.20.1.json",
        include_str!("fixtures/shoelace-2.20.1.json"),
        include_str!("generated/shoelace.rs"),
        None,
    ),
    (
        "webawesome",
        "tests/fixtures/webawesome-3.14.0.json",
        include_str!("fixtures/webawesome-3.14.0.json"),
        include_str!("generated/webawesome.rs"),
        Some("tests/fixtures/webawesome"),
    ),
];

#[test]
fn checked_in_files_are_current() {
    for (name, source, _, checked_in, package) in FIXTURES {
        let elements = package
            .into_iter()
            .fold(Elements::new(source), Elements::types);
        let fresh = elements
            .generate()
            .map_or_else(|error| error.to_string(), |generated| generated.to_string());
        assert!(fresh == checked_in, "{name}: generated file is stale");
    }
}

#[test]
fn type_coverage() -> Result<(), Box<dyn std::error::Error>> {
    for (name, _, json, _, package) in FIXTURES {
        let coverage =
            sofi_core::type_coverage(json, package.map(std::path::Path::new))?;
        let unknown: usize = coverage.unknown.iter().map(|(_, count)| count).sum();
        let mut report = format!(
            "attributes: {}\nmapped: {}\nunknown: {unknown}\n\n",
            coverage.attributes,
            coverage.attributes - unknown
        );
        for (text, count) in &coverage.unknown {
            writeln!(report, "{count:>4}  {text}")?;
        }
        write!(
            report,
            "\nproperties: {}\nmapped: {}\nhost: {}\nunknown: {}\n",
            coverage.properties,
            coverage.properties
                - coverage.host_properties
                - coverage.unknown_properties,
            coverage.host_properties,
            coverage.unknown_properties
        )?;
        write!(
            report,
            "\nevents: {}\ndetail: {}\nhost: {}\nnone: {}\n",
            coverage.events,
            coverage.detail_events,
            coverage.host_events,
            coverage.events - coverage.detail_events - coverage.host_events
        )?;
        let [slots, parts, css_properties, states] = coverage.style;
        write!(
            report,
            "\nslots: {slots}\nparts: {parts}\ncss properties: {css_properties}\nstates: {states}\n"
        )?;
        insta::assert_snapshot!(format!("coverage_{name}"), report);
    }
    Ok(())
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
    for bad in ["red; background: url(x)", "red}", "{red", "red\nx"] {
        let style = SlProgressBarStyle::new().track_color(bad).height("8px");
        assert_eq!(style.to_string(), "--height: 8px;");
    }
}
