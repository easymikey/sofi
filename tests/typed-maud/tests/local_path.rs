//! Explicit module path resolution for `local = "<prefix>" => <path>`.

#[cfg(not(feature = "htmx"))]
kitgen::ui!(local = "app" => crate::components);
#[cfg(feature = "htmx")]
kitgen::ui!(htmx, local = "app" => crate::components);

mod components {
    use crate::ui;
    use ui::prelude::*;

    #[component(crate = kitgen)]
    pub fn action_button(#[prop(into)] label: String, primary: bool, attrs: Attrs) -> Markup {
        attrs.apply(html! {
            button type="button" data-primary?[primary] { (label) }
        })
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

mod templates {
    use crate::ui;
    use ui::prelude::*;

    #[test]
    fn resolves_across_modules_without_component_use_or_mod_kit() {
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
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, local = app => self::components);
    #[cfg(feature = "htmx")]
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, htmx, local = app => self::components);

    use kitgen::Markup;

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

        #[component(props, crate = kitgen)]
        pub fn filter_input(props: FilterInputProps<'_>) -> Markup {
            props.attrs.apply(html! {
                input type="search" placeholder=(props.placeholder);
            })
        }
    }

    #[test]
    fn bind_maud_supports_ident_prefix_and_self_path() {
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

mod april_ui_priority {
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, local = "april-ui" => crate::components);

    use kitgen::Markup;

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

    #[test]
    fn explicit_local_prefix_overrides_legacy_ui_rule() {
        let rendered: Markup = html! {
            april-ui-search-bar query="priority";
            april-ui-action-button label="Go";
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
fn maud_html_supports_explicit_local_path() {
    let rendered = kitgen::maud_html!(
        local = "app" => crate::components;
        sofi_typed_maud_tests::ui;
        app-search-bar query="direct";
    );
    assert_eq!(rendered.into_string(), r#"<input type="search" value="direct">"#);
}
