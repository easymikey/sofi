//! `#[component]` functions used as local `kit-*` tags through `maud_html!`.
use maud::Markup;
use rstest::rstest;
use sofi_typed_maud_tests::ui;

mod kit {
    use kitgen::prelude::{Attrs, Props, Slot, component};
    use maud::{Markup, html};

    use self::badge as kit_badge;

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
        label: String,
        #[prop(default = String::from("button"))] kind: String,
        class: Option<&str>,
        attrs: Attrs,
    ) -> Markup {
        kitgen::html! { button type=(kind) attrs=(attrs) class=[class] { (label) } }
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
    #[props(crate = kitgen)]
    pub struct SearchProps<'a> {
        pub query: &'a str,
    }

    #[component(crate = kitgen)]
    pub fn search(props: SearchProps<'_>) -> Markup {
        html! { (props.query) }
    }

    #[derive(Clone)]
    pub struct RawProps(pub u8);

    impl From<u8> for RawProps {
        fn from(value: u8) -> Self {
            Self(value)
        }
    }

    #[component]
    pub fn raw(#[prop(into)] value: RawProps) -> Markup {
        html! { (value.0) }
    }

    #[component]
    pub fn count(props: u8) -> Markup {
        html! { (props) }
    }

    #[derive(Props)]
    #[props(crate = kitgen)]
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
    #[component(crate = kitgen)]
    pub fn link_button(button: LinkButtonProps<'_>) -> Markup {
        kitgen::html! {
            a href=(button.href) attrs=(button.attrs)
                class=[button.class]
                data-variant=(button.variant)
                target=[button.external.then_some("_blank")]
                download?[button.download]
                data-full?[button.full_width]
                data-icon=[button.icon]
                title=[button.title] {
                @if let Some(label) = button.label { (label) }
                (button.children)
            }
        }
    }

    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct OwnedPillProps {
        pub text: String,
        pub active: bool,
        pub class: Option<String>,
    }

    #[component(crate = kitgen)]
    pub fn owned_pill(OwnedPillProps { text, active, class }: OwnedPillProps) -> Markup {
        html! { span class=[class] data-active?[active] { (text) } }
    }

    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct CowBannerProps<'a> {
        pub title: std::borrow::Cow<'a, str>,
        pub subtitle: Option<std::borrow::Cow<'a, str>>,
        pub tag: Option<String>,
    }

    #[component(crate = kitgen)]
    pub fn cow_banner(props: CowBannerProps<'_>) -> Markup {
        html! {
            div data-subtitle=[props.subtitle] data-tag=[props.tag] { (props.title) }
        }
    }

    #[component]
    pub fn cow_chip(label: std::borrow::Cow<'_, str>) -> Markup {
        html! { span { (label) } }
    }

    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct CaptionProps<'a> {
        pub main: Slot<'a>,
        pub suffix: Option<Slot<'a>>,
    }

    #[component(crate = kitgen)]
    pub fn caption(props: CaptionProps<'_>) -> Markup {
        html! { (props.main) @if let Some(suffix) = props.suffix { (suffix) } }
    }

    #[component]
    pub fn note(main: Slot<'_>, suffix: Option<Slot<'_>>, children: Markup) -> Markup {
        html! { (main) (children) @if let Some(suffix) = suffix { (suffix) } }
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

use kit::{
    action as kit_action, badge as kit_badge, caption as kit_caption, card as kit_card,
    count as kit_count, cow_banner as kit_cow_banner, cow_chip as kit_cow_chip,
    link_button as kit_link_button, note as kit_note, notice_box as kit_notice_box,
    owned_pill as kit_owned_pill, raw as kit_raw, search as kit_search, sized as kit_sized,
    tray as kit_tray, wide_positional as kit_wide_positional,
};

#[rstest]
#[case::nested_card_with_flags(
    kitgen::maud_html!(ui; kit-card title="x" size=(3) solid .a #main { kit-card title="inner"; }),
    r#"<section title="x" data-size="3" data-solid class="a" id="main"><section title="inner"></section></section>"#
)]
#[case::escaped_leaf_prop(
    kitgen::maud_html!(ui; kit-badge label="<new>";),
    "<b>&lt;new&gt;</b>"
)]
#[case::nested_component_body(
    kitgen::maud_html!(ui; kit-tray .wide;),
    r#"<div class="wide"><b>in tray</b></div>"#
)]
#[case::omitted_optional_props(
    kitgen::maud_html!(ui; kit-card title="t";),
    r#"<section title="t"></section>"#
)]
#[case::merges_multiple_classes(
    kitgen::maud_html!(ui; kit-card title="" .a .b;),
    r#"<section title="" class="a b"></section>"#
)]
#[case::kebab_case_tag_dispatch(
    kitgen::maud_html!(ui; kit-notice-box text="hi";),
    "<i>hi</i>"
)]
#[case::default_prop_value(
    kitgen::maud_html!(ui; kit-sized;),
    r#"<u data-n="20"></u>"#
)]
#[case::overridden_default_prop(
    kitgen::maud_html!(ui; kit-sized n=(5);),
    r#"<u data-n="5"></u>"#
)]
#[case::duplicate_required_prop_last_wins(
    kitgen::maud_html!(ui; kit-badge label="a" label="b";),
    "<b>b</b>"
)]
#[case::into_prop_from_str(
    kitgen::maud_html!(ui; kit-action label="a";),
    r#"<button type="button">a</button>"#
)]
#[case::into_prop_from_string(
    kitgen::maud_html!(ui; kit-action label=(String::from("b")) kind="submit";),
    r#"<button type="submit">b</button>"#
)]
#[case::unmatched_type_name(
    kitgen::maud_html!(ui; kit-raw value=(kit::RawProps(7));),
    "7"
)]
#[case::unmatched_param_name(
    kitgen::maud_html!(ui; kit-count props=(8);),
    "8"
)]
fn lowers_component_tags_and_props(#[case] rendered: Markup, #[case] expected: &str) {
    assert_eq!(html(rendered), expected);
}

#[test]
fn forwards_and_escapes_extra_attributes() {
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
fn infers_borrowed_props_struct() {
    let query = String::from("documents");
    assert_eq!(html(kitgen::maud_html!(ui; kit-search query=(&query);)), query);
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

#[test]
fn explicit_custom_conversion() {
    assert_eq!(html(kitgen::maud_html!(ui; kit-raw value=(9_u8);)), "9");
}

#[test]
fn markup_props_keep_nested_components_and_children_separate() {
    let labels = ["one", "two"];
    let rendered = kitgen::maud_html!(ui;
        kit-note
            main={ kit-caption main={ @for label in labels { kit-search query=(label); } }; }
            suffix={ @if labels.contains(&"two") { "!" } } {
                "body"
            }
    );
    assert_eq!(html(rendered), "onetwobody!");
}

#[test]
fn slots_accept_borrowed_text_and_markup_in_both_component_forms() {
    let text = String::from("local");
    let rendered = kitgen::maud_html!(ui;
        kit-caption main=(text.as_str()) suffix=[Some(maud::html! { "!" })];
        kit-note main=(maud::html! { "+" }) suffix=(text.as_str());
    );
    assert_eq!(html(rendered), "local!+local");
}

#[test]
fn automatic_into_supports_str_string_and_cow_in_templates_and_builders() {
    use std::borrow::Cow;

    let borrowed = String::from("sub");
    let cow_owned = Cow::Owned(String::from("tag"));
    let rendered = kitgen::maud_html!(ui;
        kit-cow-banner title="Hello" subtitle=(borrowed.as_str()) tag=[Some(cow_owned)];
        kit-cow-chip label="chip";
    );
    assert_eq!(
        html(rendered),
        r#"<div data-subtitle="sub" data-tag="tag">Hello</div><span>chip</span>"#
    );

    let builder_rendered = maud::Render::render(
        &kit::CowBanner::new()
            .title(String::from("Owned"))
            .subtitle_opt(Some(Cow::Borrowed("opt")))
            .tag("v1"),
    );
    assert_eq!(html(builder_rendered), r#"<div data-subtitle="opt" data-tag="v1">Owned</div>"#);
}
