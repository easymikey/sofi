//! 1-to-1 cross-module component imports with `slay!`, `bind_maud!`, and `maud_html!`.

kitgen::slay!();

mod components {
    use crate::slay::{Attrs, Markup, Props, component, html};

    #[component(crate = kitgen)]
    pub fn action_button(#[prop(into)] label: String, primary: bool, attrs: Attrs) -> Markup {
        html! {
            button type="button" data-primary?[primary] attrs=(attrs) { (label) }
        }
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

mod templates {
    use crate::components::{action_button as app_action_button, search_bar as app_search_bar};
    #[cfg(feature = "htmx")]
    use crate::slay::hx_swap;
    use crate::slay::{Markup, html};

    #[test]
    fn resolves_across_modules_via_function_imports() {
        let rendered: Markup = html! {
            div {
                app-search-bar query="sofi" hx-get="/search";
                app-action-button label="Save" primary data-id="1";
                starter-notice { "CEM" }
            }
        };
        assert_eq!(
            rendered.into_string(),
            r#"<div><input hx-get="/search" type="search" value="sofi"><button data-id="1" type="button" data-primary>Save</button><starter-notice>CEM</starter-notice></div>"#
        );
    }

    #[cfg(feature = "htmx")]
    #[test]
    fn explicit_path_enforces_strict_htmx_checks() {
        let rendered: Markup = html! {
            app-search-bar query="typed" hx-get="/items" hx-swap=(hx_swap!("outerHTML")) hx-target="#list";
        };
        assert_eq!(
            rendered.into_string(),
            r##"<input hx-get="/items" hx-swap="outerHTML" hx-target="#list" type="search" value="typed">"##
        );
    }
}

mod self_path {
    #[cfg(not(feature = "htmx"))]
    kitgen::bind_maud!(sofi_typed_maud_tests::ui);
    #[cfg(feature = "htmx")]
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, htmx);

    mod components {
        use kitgen::prelude::{Attrs, Markup, Props, component, html};

        #[component(crate = kitgen)]
        pub fn pill(text: &str) -> Markup {
            html! { span { (text) } }
        }

        #[derive(Props)]
        #[props(crate = kitgen)]
        pub struct FilterInputProps<'a> {
            pub placeholder: &'a str,
            pub attrs: Attrs,
        }

        #[component(crate = kitgen)]
        pub fn filter_input(
            FilterInputProps { placeholder, attrs }: FilterInputProps<'_>,
        ) -> Markup {
            html! {
                input type="search" placeholder=(placeholder) attrs=(attrs);
            }
        }
    }

    use self::components::{filter_input as app_filter_input, pill as app_pill};

    #[test]
    fn bind_maud_supports_aliased_self_imports() {
        let rendered: Markup = html! {
            app-pill text="self";
            app-filter-input placeholder="Search" hx-get="/q";
            ui-button { "Web" }
        };
        assert_eq!(
            rendered.into_string(),
            r#"<span>self</span><input hx-get="/q" type="search" placeholder="Search"><ui-button>Web</ui-button>"#
        );
    }
}

mod shop_ui_priority {
    kitgen::bind_maud!(sofi_typed_maud_tests::ui);

    use crate::components::{
        action_button as shop_ui_action_button, search_bar as shop_ui_search_bar,
    };

    mod kit {
        use kitgen::{Markup, component, html};

        #[component(crate = kitgen)]
        pub fn badge(label: &str) -> Markup {
            html! { i { (label) } }
        }
    }

    mod other_ui {
        use kitgen::{Markup, component, html};

        #[component(crate = kitgen)]
        pub fn chip(name: &str) -> Markup {
            html! { b { (name) } }
        }
    }

    use self::{kit::badge as kit_badge, other_ui::chip as other_ui_chip};

    #[test]
    fn explicit_component_aliases_compose_freely() {
        let rendered: Markup = html! {
            shop-ui-search-bar query="priority";
            shop-ui-action-button label="Go";
            other-ui-chip name="legacy";
            kit-badge label="kit";
        };
        assert_eq!(
            rendered.into_string(),
            r#"<input type="search" value="priority"><button type="button">Go</button><b>legacy</b><i>kit</i>"#
        );
    }
}

#[test]
fn maud_html_supports_imported_components() {
    use crate::components::search_bar as app_search_bar;
    let rendered = kitgen::maud_html!(
        sofi_typed_maud_tests::ui;
        app-search-bar query="direct";
    );
    assert_eq!(rendered.into_string(), r#"<input type="search" value="direct">"#);
}
