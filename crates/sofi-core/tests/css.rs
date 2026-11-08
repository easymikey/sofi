#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Own and inherited slots, CSS parts, custom properties and states.

#[path = "generated/css.rs"] pub mod css;

use css::{CssProperty, Part, Slot, State, XCss, XCssCssVar, XCssPart, XCssState};
use sofi_core::html::Elements;

#[test]
fn checked_in_file_is_current() {
    let fresh = Elements::new("tests/fixtures/css.json")
        .generate()
        .map_or_else(|error| error.to_string(), |generated| generated.to_string());
    assert_eq!(fresh, include_str!("generated/css.rs"));
}

#[test]
fn lists_own_then_inherited_names() {
    let slot = |name, description| Slot { name, description };
    assert_eq!(
        XCss::SLOTS,
        &[
            slot("", "Content."),
            slot("prefix", "Own prefix."),
            slot("suffix", "Inherited suffix."),
        ]
    );
    let part = |name, description| Part { name, description };
    assert_eq!(
        XCss::PARTS,
        &[
            part("base", "Own base."),
            part("label", ""),
            part("base-wrapper", "Inherited wrapper."),
        ]
    );
    assert_eq!(
        XCss::CSS_PROPERTIES,
        &[
            CssProperty {
                name: "--border-radius",
                description: "Corner radius.",
                syntax: None,
                default: None,
            },
            CssProperty {
                name: "--sl-input-height-small",
                description: "Inherited height.",
                syntax: Some("<length>"),
                default: Some("1.875rem"),
            },
        ]
    );
    assert_eq!(
        XCss::STATES,
        &[
            State {
                name: "checked",
                description: "When checked."
            },
            State {
                name: "loading",
                description: ""
            },
        ]
    );
    assert_eq!(XCssPart::BaseWrapper.as_str(), "base-wrapper");
    assert_eq!(XCssCssVar::BorderRadius.as_str(), "--border-radius");
    assert_eq!(
        XCssCssVar::SlInputHeightSmall.as_str(),
        "--sl-input-height-small"
    );
    assert_eq!(XCssState::Loading.as_str(), "loading");
}

#[test]
fn state_selector() {
    assert_eq!(XCssState::Loading.selector("x-css"), "x-css:state(loading)");
}
