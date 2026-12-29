//! Public `slay!(pub)` exports are available inside nested modules.

kitgen::slay!(pub);

mod views {
    pub mod kit {
        use crate::slay::{Attrs, Markup, Props, component, html};

        #[component(crate = kitgen)]
        pub fn action_button(label: &str) -> Markup {
            html! { button { (label) } }
        }

        #[derive(Props)]
        #[props(crate = kitgen)]
        pub struct SearchBarProps<'a> {
            pub query: &'a str,
            pub attrs: Attrs,
        }

        #[component(crate = kitgen)]
        pub fn search_bar(SearchBarProps { query, attrs }: SearchBarProps<'_>) -> Markup {
            html! {
                input type="search" value=(query) attrs=(attrs);
            }
        }
    }
}

mod consumer {
    #[cfg(feature = "htmx")]
    use crate::slay::hx_swap;
    use crate::slay::{Markup, html};
    use crate::views::kit::{action_button as app_action_button, search_bar as app_search_bar};

    #[test]
    fn exported_slay_html_resolves_imported_components() {
        let rendered: Markup = html! {
            app-action-button label="Submit";
            app-search-bar query="docs" hx-get="/docs";
            starter-notice { "Ready" }
        };
        assert_eq!(
            rendered.into_string(),
            r#"<button>Submit</button><input hx-get="/docs" type="search" value="docs"><starter-notice>Ready</starter-notice>"#
        );
    }

    #[cfg(feature = "htmx")]
    #[test]
    fn exported_ui_html_with_htmx_supports_hx_swap() {
        let rendered: Markup = html! {
            app-search-bar query="swap" hx-swap=(hx_swap!("delete"));
        };
        assert_eq!(
            rendered.into_string(),
            r#"<input hx-swap="delete" type="search" value="swap">"#
        );
    }
}
