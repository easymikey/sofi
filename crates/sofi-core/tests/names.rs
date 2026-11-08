#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Awkward names: the `names` fixture compiles, and no file repeats a type
//! name.
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]

#[expect(
    clippy::too_many_lines,
    reason = "the fixture element has many attributes"
)]
#[path = "generated/names.rs"]
pub mod names;

use std::{collections::BTreeSet, error::Error};

use names::{Level, Size, Size2, XA, XAB, XAMode, XD};
use rstest::rstest;
use sofi_core::html::Elements;

fn generated() -> String {
    Elements::new("tests/fixtures/names.json")
        .types("tests/fixtures/names")
        .generate()
        .map_or_else(|error| error.to_string(), |generated| generated.to_string())
}

#[test]
fn checked_in_file_is_current() {
    assert_eq!(generated(), include_str!("generated/names.rs"));
}

fn renamed_fields_html() -> String {
    XA {
        r#type: Some("t".to_owned()),
        self_: Some("s".to_owned()),
        foo_bar_2: Some(2.0),
        children_2: Some("c".to_owned()),
        children: names::Html::Raw("<b></b>".to_owned()),
        mode: Some(XAMode::Empty),
        level: Some(Level::High),
        ..XA::default()
    }
    .to_string()
}

#[rstest]
#[case(" type=\"t\"")]
#[case(" self=\"s\"")]
#[case(" foo-bar=\"2\"")]
#[case(" children=\"c\"")]
#[case(" mode=\"\"")]
#[case(" level=\"2\"")]
#[case("><b></b></x-a>")]
fn renders_renamed_fields_under_original_names(#[case] part: &str) {
    let html = renamed_fields_html();
    assert!(html.contains(part), "{part} missing in {html}");
}

#[test]
fn renders_enum_variants_under_original_values() {
    assert_eq!(XAMode::Empty2.as_str(), " ");
    assert_eq!(XAMode::V1_2.as_str(), "1.2");
}

#[test]
fn same_alias_name_with_different_definitions_stays_apart() {
    assert_eq!(XAB::default().size.unwrap_or_default(), Size2::Tiny);
    assert_eq!(XD::default().size.unwrap_or_default(), Size::Small);
}

/// The name of a struct item.
fn struct_name(item: &syn::Item) -> Option<String> {
    let syn::Item::Struct(item) = item else {
        return None;
    };
    Some(item.ident.to_string())
}

/// The name of an enum item.
fn enum_name(item: &syn::Item) -> Option<String> {
    let syn::Item::Enum(item) = item else {
        return None;
    };
    Some(item.ident.to_string())
}

/// Names of the structs and enums at the top level of `source`.
fn type_names(source: &str) -> syn::Result<Vec<String>> {
    Ok(syn::parse_file(source)?
        .items
        .iter()
        .filter_map(|item| struct_name(item).or_else(|| enum_name(item)))
        .collect())
}

#[rstest]
#[case(include_str!("generated/button.rs"))]
#[case(include_str!("generated/json.rs"))]
#[case(include_str!("generated/names.rs"))]
#[case(include_str!("generated/lion.rs"))]
#[case(include_str!("generated/material_web.rs"))]
#[case(include_str!("generated/shoelace.rs"))]
#[case(include_str!("generated/webawesome.rs"))]
fn every_fixture_has_unique_type_names(
    #[case] source: &str,
) -> Result<(), Box<dyn Error>> {
    let names = type_names(source)?;
    let unique: BTreeSet<&String> = names.iter().collect();
    assert_eq!(
        unique.len(),
        names.len(),
        "repeated type names in {names:?}"
    );
    Ok(())
}
