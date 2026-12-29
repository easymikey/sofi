//! Public `slay!(pub)` exposes checked templates and runtime helpers on `slay`.

kitgen::slay!(pub);

/// Public local components using the shared schema.
pub mod store_kit {
    use crate::slay::{Attrs, Markup, Props, component, html};

    /// Properties for [`notice_card`].
    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct NoticeCardProps<'a> {
        title: &'a str,
        attrs: Attrs,
        children: Markup,
    }

    /// Renders a notice card with forwarded attributes.
    #[component(crate = kitgen)]
    pub fn notice_card(props: NoticeCardProps<'_>) -> Markup {
        html! {
            section attrs=(props.attrs) {
                h2 { (props.title) }
                (props.children)
            }
        }
    }
}

#[cfg(test)]
mod consumer {
    #[cfg(feature = "htmx")]
    use crate::slay::hx_swap;
    use crate::slay::{self, Html, Markup, ToHtml, display, html, html_lazy, json_script};
    use crate::store_kit::notice_card as store_kit_notice_card;

    #[test]
    fn public_lazy_macro_keeps_the_bound_schema() {
        fn notice(count: usize) -> impl ToHtml {
            html_lazy! { starter-notice { (display(count)) } }
        }
        let fragment = notice(3);
        let _: Html = slay::html! { (fragment) (fragment) };
    }

    #[test]
    fn exported_ui_streams_json_without_an_id() {
        let script = json_script(None, "null");
        assert_eq!(
            html! { (script) }.into_string(),
            r#"<script type="application/json">null</script>"#
        );
    }

    #[test]
    fn exported_ui_renders_cem_and_local_components() {
        let rendered: Markup = html! {
            store-kit-notice-card title="Release" data-kind="info" {
                starter-notice { "Ready" }
            }
        };
        assert_eq!(
            rendered.into_string(),
            r#"<section data-kind="info"><h2>Release</h2><starter-notice>Ready</starter-notice></section>"#
        );
    }

    #[cfg(feature = "htmx")]
    #[test]
    fn exported_ui_supports_htmx_swap() {
        let rendered: Markup = html! {
            store-kit-notice-card title="Delete" {
                starter-notice hx-swap=(hx_swap!("delete")) { "Gone" }
            }
        };
        assert_eq!(
            rendered.into_string(),
            r#"<section><h2>Delete</h2><starter-notice hx-swap="delete">Gone</starter-notice></section>"#
        );
    }

    #[cfg(feature = "used-bundle")]
    #[test]
    fn exported_slay_exposes_head_and_scripts() {
        let head: Markup = html! { (slay::head()) };
        assert!(!head.into_string().is_empty());
        let scripts: Markup = html! { (slay::scripts()) };
        assert_eq!(
            scripts.into_string(),
            r#"<script defer src="/vendor/starter-kit@1.0.0/notice-helper.js"></script>"#
        );
    }
}
