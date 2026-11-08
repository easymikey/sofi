#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! The generated element structs: `new()`, one setter per field,
//! `__sofi_globals!` for the HTML global attributes, and the names setters
//! leave to traits.

#[path = "generated/button.rs"] pub mod button;
#[path = "generated/reserved.rs"] pub mod reserved;

use button::{Html, SlButton, SlButtonVariant};

const RESERVED: &str = r#"{
  "schemaVersion": "1.0.0",
  "modules": [{
    "kind": "javascript-module",
    "path": "x.js",
    "declarations": [{
      "kind": "class",
      "name": "XA",
      "customElement": true,
      "tagName": "x-a",
      "attributes": [
        { "name": "new", "type": { "text": "string" } },
        { "name": "clone", "type": { "text": "string" } },
        { "name": "into", "type": { "text": "string" } },
        { "name": "to-string", "type": { "text": "string" } }
      ]
    }]
  }]
}"#;

#[test]
fn setters_chain_into_markup() {
    let busy = true;
    let save = SlButton::new()
        .variant(SlButtonVariant::Primary)
        .disabled(busy)
        .id("save")
        .children("Save");
    assert_eq!(
        format!("<form>{save}</form>"),
        r#"<form><sl-button disabled variant="primary" id="save">Save</sl-button></form>"#
    );
}

#[test]
fn new_equals_default() {
    assert_eq!(SlButton::new(), SlButton::default());
}

#[test]
fn fields_stay_public_for_an_option() {
    let maybe_label = Some("Go".to_owned());
    let button = SlButton {
        label: maybe_label,
        ..SlButton::new().disabled(true)
    };
    assert_eq!(
        button.to_string(),
        r#"<sl-button label="Go" disabled></sl-button>"#
    );
}

#[test]
fn pair_setters_append_and_slots_set() {
    let button = SlButton::new()
        .aria("label", "Save")
        .aria("busy", "true")
        .data("id", "7")
        .hidden(true)
        .prefix("icon");
    assert_eq!(
        button.to_string(),
        r#"<sl-button hidden aria-label="Save" aria-busy="true" data-id="7"><span slot="prefix" style="display:contents">icon</span></sl-button>"#
    );
}

#[test]
fn reserved_names_take_a_suffix() {
    let code =
        sofi_core::generate(RESERVED, "x.json", None).unwrap_or_else(|e| e.to_string());
    for setter in ["new_2", "clone_2", "into_2", "to_string_2"] {
        assert!(
            code.contains(&format!("pub fn {setter}(")),
            "no setter {setter} in:\n{code}"
        );
    }
    assert!(code.contains("pub fn new() -> Self"), "no constructor");
}

#[test]
fn elements_nest_and_mix_with_text() {
    let badge = SlButton::new().disabled(true).children("3");
    let outer = SlButton::new().children([Html::from("Inbox <"), badge.clone().into()]);
    assert_eq!(
        outer.to_string(),
        "<sl-button>Inbox &lt;<sl-button disabled>3</sl-button></sl-button>"
    );
    assert_eq!(
        SlButton::new().children(badge.clone()).to_string(),
        "<sl-button><sl-button disabled>3</sl-button></sl-button>"
    );
    assert_eq!(
        SlButton::new().children([badge.clone(), badge]).to_string(),
        "<sl-button><sl-button disabled>3</sl-button><sl-button disabled>3</sl-button></sl-button>"
    );
}

#[test]
fn no_parts_is_the_default_content() {
    assert_eq!(Html::from(<[Html; 0]>::default()), Html::default());
    assert_eq!(Html::from([Html::from("a")]), Html::from("a"));
}

#[test]
fn an_attribute_named_default_gets_a_numbered_setter() {
    let tabs = reserved::XTabs::new().default_2("a");
    assert_eq!(tabs.to_string(), r#"<x-tabs default="a"></x-tabs>"#);
}
