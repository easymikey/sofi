//! Public `ui!(pub ..., local = "app" => crate::views::kit)` exports `ui::html!` and `ui::prelude::*`.

#[cfg(not(feature = "htmx"))]
kitgen::ui!(pub local = "app" => crate::views::kit);
#[cfg(feature = "htmx")]
kitgen::ui!(pub htmx, local = "app" => crate::views::kit);

mod views {
    pub mod kit {
        use crate::ui;
        use ui::prelude::*;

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

        #[component(props, crate = kitgen)]
        pub fn search_bar(props: SearchBarProps<'_>) -> Markup {
            props.attrs.apply(html! {
                input type="search" value=(props.query);
            })
        }
    }
}

mod consumer {
    use crate::ui;
    use ui::prelude::*;

    #[test]
    fn exported_ui_html_resolves_explicit_path_without_component_imports() {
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
