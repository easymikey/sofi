#![cfg(feature = "experimental-components")]
//! `#[component]` functions used as local `kit-*` tags through `maud_html!`.
use maud::Markup;
use sofi_typed_maud_tests::ui;

mod kit {
    use kitgen::{Props, component, components::Attrs};
    use maud::{Markup, html};

    use crate::kit;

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

    #[derive(Props)]
    pub struct LinkButtonProps<'a> {
        pub href: &'a str,
        pub label: Option<&'a str>,
        #[prop(default = "outlined")]
        pub variant: &'a str,
        pub external: bool,
        pub download: bool,
        pub full_width: bool,
        pub icon: Option<&'static str>,
        pub title: Option<&'a str>,
        pub class: Option<&'a str>,
        pub children: Markup,
        pub attrs: Attrs,
    }

    #[deny(clippy::too_many_arguments)]
    #[component(props)]
    pub fn link_button(props: LinkButtonProps<'_>) -> Markup {
        props.attrs.apply(html! {
            a href=(props.href)
                class=[props.class]
                data-variant=(props.variant)
                target=[props.external.then_some("_blank")]
                download?[props.download]
                data-full?[props.full_width]
                data-icon=[props.icon]
                title=[props.title] {
                @if let Some(label) = props.label { (label) }
                (props.children)
            }
        })
    }

    #[derive(Props)]
    pub struct OwnedPillProps {
        #[prop(into)]
        pub text: String,
        pub active: bool,
        pub class: Option<String>,
    }

    #[component]
    pub fn owned_pill(#[props] OwnedPillProps { text, active, class }: OwnedPillProps) -> Markup {
        html! { span class=[class] data-active?[active] { (text) } }
    }

    #[deny(clippy::too_many_arguments)]
    #[component]
    pub fn wide_positional(
        a: &str,
        b: Option<&str>,
        c: bool,
        d: Option<u8>,
        #[prop(default = 1)] e: u8,
        f: bool,
        g: Option<&str>,
        h: bool,
        i: Option<u16>,
    ) -> Markup {
        html! {
            div data-a=(a) data-b=[b] data-c?[c] data-d=[d] data-e=(e) data-f?[f] data-g=[g] data-h?[h] data-i=[i] {}
        }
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

#[test]
fn props_struct_component_supports_flags_optional_brackets_attrs_and_children() {
    let maybe_title = Some("Open docs");
    let no_icon: Option<&'static str> = None;
    let is_external = true;
    let is_download = false;
    let rendered = kitgen::maud_html!(ui;
        kit-link-button
            href="/docs"
            label=[Some("Docs")]
            external?[is_external]
            download?[is_download]
            full-width[true]
            icon=[no_icon]
            title=[maybe_title]
            data-shortcut="o"
            .cta .cta-primary[true] {
            span { "->" }
        }
    );
    assert_eq!(
        html(rendered),
        r#"<a data-shortcut="o" href="/docs" class="cta cta-primary" data-variant="outlined" target="_blank" data-full title="Open docs">Docs<span>-&gt;</span></a>"#
    );
}

#[test]
fn owned_props_struct_with_param_attr_and_destructuring() {
    let active = false;
    let rendered = kitgen::maud_html!(ui;
        kit-owned-pill text="Beta" active?[active] .pill;
    );
    assert_eq!(html(rendered), r#"<span class="pill">Beta</span>"#);
}

#[test]
fn many_positional_props_compile_under_deny_too_many_arguments_with_runtime_options() {
    let b = Some("bee");
    let d: Option<u8> = None;
    let flag = true;
    let rendered = kitgen::maud_html!(ui;
        kit-wide-positional a="ok" b=[b] c?[flag] d=[d] f[!flag] h;
    );
    assert_eq!(html(rendered), r#"<div data-a="ok" data-b="bee" data-c data-e="1" data-h></div>"#);
}
