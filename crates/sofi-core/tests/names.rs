#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Awkward names: the `names` fixture compiles, and no file repeats a type
//! name.

#[expect(
    clippy::too_many_lines,
    reason = "the fixture element has many attributes"
)]
#[path = "generated/names.rs"]
pub mod names;

use names::{Level, Size, Size2, XA, XAB, XAMode, XD};

const FIXTURE: &str = include_str!("fixtures/names.json");
const PACKAGE: &str = "tests/fixtures/names";

fn generated() -> String {
    sofi_core::generate(FIXTURE, "tests/fixtures/names.json", Some(PACKAGE.as_ref()))
        .unwrap_or_else(|error| error.to_string())
}

#[test]
fn checked_in_file_is_current() {
    assert_eq!(generated(), include_str!("generated/names.rs"));
}

#[test]
fn renders_renamed_fields_under_original_names() {
    let element = XA {
        r#type: Some("t".to_owned()),
        self_: Some("s".to_owned()),
        foo_bar_2: Some(2.0),
        children_2: Some("c".to_owned()),
        children: names::Html::Raw("<b></b>".to_owned()),
        mode: Some(XAMode::Empty),
        level: Some(Level::High),
        ..XA::default()
    };
    let html = element.to_string();
    for part in [
        " type=\"t\"",
        " self=\"s\"",
        " foo-bar=\"2\"",
        " children=\"c\"",
        " mode=\"\"",
        " level=\"2\"",
        "><b></b></x-a>",
    ] {
        assert!(html.contains(part), "{part} missing in {html}");
    }
    assert_eq!(XAMode::Empty2.as_str(), " ");
    assert_eq!(XAMode::V1_2.as_str(), "1.2");
}

#[test]
fn same_alias_name_with_different_definitions_stays_apart() {
    assert_eq!(XAB::default().size.unwrap_or_default(), Size2::Tiny);
    assert_eq!(XD::default().size.unwrap_or_default(), Size::Small);
}

/// Names of the structs and enums at the top level of `source`.
fn type_names(source: &str) -> syn::Result<Vec<String>> {
    Ok(syn::parse_file(source)?
        .items
        .iter()
        .filter_map(|item| {
            if let syn::Item::Struct(item) = item {
                return Some(item.ident.to_string());
            }
            if let syn::Item::Enum(item) = item {
                return Some(item.ident.to_string());
            }
            None
        })
        .collect())
}

/// Whether `source` parses and names no struct or enum twice.
fn has_unique_type_names(source: &str) -> bool {
    type_names(source).is_ok_and(|names| {
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        unique.len() == names.len()
    })
}

#[test]
fn every_fixture_has_unique_type_names() {
    let files = [
        ("button", include_str!("generated/button.rs")),
        ("json", include_str!("generated/json.rs")),
        ("names", include_str!("generated/names.rs")),
        ("lion", include_str!("generated/lion.rs")),
        ("material_web", include_str!("generated/material_web.rs")),
        ("shoelace", include_str!("generated/shoelace.rs")),
        ("webawesome", include_str!("generated/webawesome.rs")),
    ];
    let failing: Vec<&str> = files
        .iter()
        .filter(|(_, source)| !has_unique_type_names(source))
        .map(|(file, _)| *file)
        .collect();
    assert!(failing.is_empty(), "repeated type names in {failing:?}");
}
