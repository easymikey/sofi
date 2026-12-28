//! Public `ui!(pub)` and `ui!(pub htmx)` bindings export `ui`, `ui::html!` and `ui::prelude::*`.

#[cfg(not(feature = "htmx"))]
kitgen::ui!(pub);
#[cfg(feature = "htmx")]
kitgen::ui!(pub htmx);

/// Public local component module authored against `ui::prelude::*`.
pub mod store_kit {
    use crate::ui;
    use ui::prelude::*;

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
        props.attrs.apply(html! {
            section {
                h2 { (props.title) }
                (props.children)
            }
        })
    }
}

#[cfg(test)]
mod consumer {
    use crate::{store_kit, ui};
    use ui::prelude::*;

    #[test]
    fn exported_ui_prelude_renders_cem_and_local_components() {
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
    fn exported_ui_prelude_supports_htmx_swap() {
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
    fn exported_ui_prelude_exposes_bundle_head_markup() {
        let head: Markup = html! { (crate::ui::bundle_head_markup()) };
        assert!(!head.into_string().is_empty());
        let scripts: Markup = html! { (crate::ui::scripts_markup()) };
        assert_eq!(
            scripts.into_string(),
            r#"<script defer src="/vendor/starter-kit@1.0.0/htmx.min.js"></script>"#
        );
    }
}
