//! Scope-resolved kebab-case local components via `local = "<prefix>"` and `local = ident`.

#[cfg(not(feature = "htmx"))]
kitgen::ui!(local = "app");
#[cfg(feature = "htmx")]
kitgen::ui!(htmx, local = "app");

use ui::prelude::*;

#[component(crate = kitgen)]
fn action_button(#[prop(into)] label: String, primary: bool, attrs: Attrs) -> Markup {
    attrs.apply(html! {
        button type="button" data-primary?[primary] { (label) }
    })
}

mod widgets {
    use crate::ui;
    use ui::prelude::*;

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

mod kit {
    use crate::ui;
    use ui::prelude::*;

    #[component(crate = kitgen)]
    pub fn badge(text: &str) -> Markup {
        html! { span { (text) } }
    }
}

mod store_kit {
    use crate::ui;
    use ui::prelude::*;

    #[component(crate = kitgen)]
    pub fn pill(label: &str) -> Markup {
        html! { em { (label) } }
    }
}

mod acme_ui {
    use crate::ui;
    use ui::prelude::*;

    #[component(crate = kitgen)]
    pub fn chip(name: &str) -> Markup {
        html! { b { (name) } }
    }
}

use widgets::SearchBar;

#[test]
fn same_file_positional_component_resolves_without_mod_kit() {
    let rendered: Markup = html! {
        app-action-button label="Save" primary data-test="ok";
    };
    assert_eq!(
        rendered.into_string(),
        r#"<button data-test="ok" type="button" data-primary>Save</button>"#
    );
}

#[test]
fn cross_module_props_component_resolves_via_use_and_preserves_other_dispatch_modes() {
    let rendered: Markup = html! {
        div {
            app-search-bar query="rust" hx-get="/search";
            app-action-button label="Go";
            kit-badge text="local-kit";
            store-kit-pill label="compound-kit";
            acme-ui-chip name="compound-ui";
            starter-notice { "CEM" }
        }
    };
    assert_eq!(
        rendered.into_string(),
        r#"<div><input hx-get="/search" type="search" value="rust"><button type="button">Go</button><span>local-kit</span><em>compound-kit</em><b>compound-ui</b><starter-notice>CEM</starter-notice></div>"#
    );
}

#[cfg(feature = "htmx")]
#[test]
fn scope_local_component_enforces_strict_htmx_checks_with_ui_htmx_local() {
    let rendered: Markup = html! {
        app-search-bar query="typed" hx-get="/items" hx-swap="outerHTML" hx-target="#results";
    };
    assert_eq!(
        rendered.into_string(),
        r##"<input hx-get="/items" hx-swap="outerHTML" hx-target="#results" type="search" value="typed">"##
    );
}

mod bound_ident {
    #[cfg(not(feature = "htmx"))]
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, local = app);
    #[cfg(feature = "htmx")]
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, htmx, local = app);

    use crate::widgets::SearchBar;
    use kitgen::{Markup, component};

    #[component]
    fn action_button(label: &str) -> Markup {
        html! { button { (label) } }
    }

    #[test]
    fn bind_maud_supports_ident_prefix_and_htmx_with_cross_module_props() {
        let rendered: Markup = html! {
            app-action-button label="Run";
            app-search-bar query="q" hx-get="/q";
            ui-button { "Web" }
        };
        assert_eq!(
            rendered.into_string(),
            r#"<button>Run</button><input hx-get="/q" type="search" value="q"><ui-button>Web</ui-button>"#
        );
    }
}

mod bound_hyphenated {
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, local = "my-app");

    use crate::widgets::SearchBar;
    use kitgen::Markup;

    #[test]
    fn hyphenated_local_prefix_resolves_in_current_scope() {
        let rendered: Markup = html! {
            my-app-search-bar query="hyphen";
        };
        assert_eq!(rendered.into_string(), r#"<input type="search" value="hyphen">"#);
    }
}
