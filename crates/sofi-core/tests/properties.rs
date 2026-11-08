#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Properties without an attribute and host-typed attributes.

#[path = "generated/properties.rs"] pub mod properties;

use properties::{Property, XProps};
use sofi_core::html::Elements;

#[test]
fn checked_in_file_is_current() {
    let fresh = Elements::new("tests/fixtures/properties.json")
        .generate()
        .map_or_else(|error| error.to_string(), |generated| generated.to_string());
    assert_eq!(fresh, include_str!("generated/properties.rs"));
}

#[test]
fn lists_properties_and_renders_attributes_only() {
    let property = |name, ty, readonly| Property { name, ty, readonly };
    assert_eq!(
        XProps::PROPERTIES,
        &[
            property("value", "string", false),
            property("validity", "ValidityState", true),
            property("formatter", "(value: number) => string", false),
            property("dates", "Date[]", false),
            property("inherited", "number", false),
            property("form", "HTMLFormElement | null", true),
        ]
    );
    let element = XProps {
        anchor: Some("a".to_owned()),
        target: Some("t".to_owned()),
        label: Some("l".to_owned()),
        ..Default::default()
    };
    assert_eq!(
        element.to_string(),
        "<x-props anchor=\"a\" target=\"t\" label=\"l\"></x-props>"
    );
}
