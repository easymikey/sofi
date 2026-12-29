//! A downstream crate using the shared UI crate's checked macros and component API.

use sofi_typed_maud_tests::slay::*;

#[component(crate = kitgen)]
fn my_btn(r#type: &str, r#for: Option<&str>, r#async: bool) -> Html {
    assert!(matches!(
        (r#type, r#for, r#async),
        ("submit", Some("account"), true) | ("reset", None, false)
    ));
    html! {}
}

#[test]
fn keyword_props_accept_template_and_raw_rust_spellings() {
    let _: Html = html! {
        my-btn type="submit" for="account" async;
        my-btn r#type="submit" r#for=[Some("account")] r#async[true];
        my-btn type="reset" for=[None] async?[false];
    };
}

#[derive(Props)]
#[props(crate = kitgen)]
struct LabelProps<'a> {
    once: bool,
    only: bool,
    role: &'a str,
    slot: &'a str,
    style: &'a str,
}

#[component(crate = kitgen)]
fn plain_label(props: LabelProps<'_>) -> Html {
    assert!(props.once && props.only);
    assert_eq!((props.role, props.slot, props.style), ("status", "footer", "muted"));
    html! {}
}

#[derive(Props)]
#[props(crate = kitgen)]
struct NoticeProps<'a> {
    once: bool,
    only: bool,
    online: bool,
    role: &'a str,
    slot: &'a str,
    style: &'a str,
    attrs: Attrs,
}

#[component(crate = kitgen)]
fn app_notice(props: NoticeProps<'_>) -> Html {
    assert!(props.once && props.only && props.online);
    assert_eq!((props.role, props.slot, props.style), ("alert", "header", "urgent"));
    assert_eq!(props.attrs, Attrs::new().with("onclick", Some("dismiss()".into())));
    html! {}
}

#[test]
fn declared_props_win_with_and_without_forwarding() {
    let _: Html = html! {
        plain-label once only[true] role="status" slot="footer" style="muted";
        app-notice once[true] only online role="alert" slot="header" style="urgent" onclick="dismiss()";
    };
}

#[component(crate = kitgen)]
fn styled_badge(style: String, attrs: Attrs) -> Html {
    assert_eq!(style, "color:red;");
    assert_eq!(attrs, Attrs::new());
    html! {}
}

#[component(crate = kitgen)]
fn app_badge(attrs: Attrs) -> Html {
    let expected = Attrs::new()
        .with("role", Some("status".into()))
        .with("slot", Some("footer".into()))
        .with("style", Some("color:red;".into()));
    assert_eq!(attrs, expected);
    html! {}
}

#[test]
fn style_blocks_prefer_declared_props_and_undeclared_globals_reach_attrs() {
    let _: Html = html! {
        styled-badge style={ color: "red"; };
        app-badge role="status" slot="footer" style={ color: "red"; };
        app-badge role=[Some("status")] slot=[Some("footer")] style=[Some("color:red;")];
    };
}
