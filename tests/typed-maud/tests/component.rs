#![cfg(feature = "experimental-components")]
//! `#[component]` functions used as local `kit-*` tags through `maud_html!`.
use maud::Markup;
use sofi_typed_maud_tests::ui;

mod kit {
    use crate::kit;
    use kitgen::{component, components::Attrs};
    use maud::{Markup, html};

    #[component]
    pub fn card(
        title: &str,
        size: Option<u8>,
        solid: bool,
        class: Option<&str>,
        id: Option<&str>,
        children: Markup,
    ) -> Markup {
        html! {
            section title=(title) data-size=[size] data-solid[solid] class=[class] id=[id] { (children) }
        }
    }

    #[component]
    pub fn action(
        #[prop(into)] label: String,
        #[prop(into, default = String::from("button"))] kind: String,
        class: Option<&str>,
        attrs: Attrs,
    ) -> Markup {
        attrs.apply(html! { button type=(kind) class=[class] { (label) } })
    }

    #[component]
    pub fn badge(label: &str) -> Markup {
        html! { b { (label) } }
    }

    #[component]
    pub fn tray(class: Option<&str>) -> Markup {
        // A component used inside another component's body.
        kitgen::maud_html!(sofi_typed_maud_tests::ui; div class=[class] { kit-badge label="in tray"; })
    }

    #[component]
    pub fn sized(#[prop(default = 20)] n: u8) -> Markup {
        html! { u data-n=(n) {} }
    }

    #[component]
    pub fn notice_box(text: &str) -> Markup {
        html! { i { (text) } }
    }
}

fn html(markup: Markup) -> String {
    markup.into_string()
}

#[test]
fn renders_props_flags_class_id_and_nested_children() {
    let rendered = kitgen::maud_html!(ui; kit-card title="x" size=(3) solid .a #main { kit-card title="inner"; });
    assert_eq!(
        html(rendered),
        r#"<section title="x" data-size="3" data-solid class="a" id="main"><section title="inner"></section></section>"#
    );
}

#[test]
fn component_without_children() {
    assert_eq!(html(kitgen::maud_html!(ui; kit-badge label="<new>";)), "<b>&lt;new&gt;</b>");
}

#[test]
fn component_uses_another_component_in_its_body() {
    assert_eq!(
        html(kitgen::maud_html!(ui; kit-tray .wide;)),
        r#"<div class="wide"><b>in tray</b></div>"#
    );
}

#[test]
fn omitted_optional_props_render_without_their_attributes() {
    assert_eq!(
        html(kitgen::maud_html!(ui; kit-card title="t";)),
        r#"<section title="t"></section>"#
    );
}

#[test]
fn class_appends() {
    assert_eq!(
        html(kitgen::maud_html!(ui; kit-card title="" .a .b;)),
        r#"<section title="" class="a b"></section>"#
    );
}

#[test]
fn snake_case_function_becomes_pascal_case_struct() {
    assert_eq!(html(kitgen::maud_html!(ui; kit-notice-box text="hi";)), "<i>hi</i>");
}

#[test]
fn defaulted_props_use_their_default() {
    assert_eq!(html(kitgen::maud_html!(ui; kit-sized;)), r#"<u data-n="20"></u>"#);
    assert_eq!(html(kitgen::maud_html!(ui; kit-sized n=(5);)), r#"<u data-n="5"></u>"#);
}

#[test]
fn required_prop_can_be_set_twice() {
    assert_eq!(html(kitgen::maud_html!(ui; kit-badge label="a" label="b";)), "<b>b</b>");
}

#[test]
fn raw_attributes_are_forwarded_and_escaped() {
    let maybe = Some("<l>");
    let none: Option<&str> = None;
    let rendered = kitgen::maud_html!(ui;
        kit-action hx-post=("/x?a=1&b=2") data-confirm="y" aria-label=[maybe] data-gone=[none]
            data-flag[true] data-off[false] .wide[true] .narrow[false] .base label="Go";
    );
    assert_eq!(
        html(rendered),
        r#"<button hx-post="/x?a=1&amp;b=2" data-confirm="y" aria-label="&lt;l&gt;" data-flag type="button" class="wide base">Go</button>"#
    );
}

#[test]
fn into_accepts_str_and_string() {
    assert_eq!(
        html(kitgen::maud_html!(ui; kit-action label="a";)),
        r#"<button type="button">a</button>"#
    );
    let owned = String::from("b");
    assert_eq!(
        html(kitgen::maud_html!(ui; kit-action label=(owned) kind="submit";)),
        r#"<button type="submit">b</button>"#
    );
}
