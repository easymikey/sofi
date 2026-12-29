//! Multiple component aliases in one template alongside CEM tags.

kitgen::slay!(pub);

mod app {
    use kitgen::prelude::*;

    #[component(crate = kitgen)]
    pub fn label() -> Markup {
        html! { "app" }
    }
}

mod admin {
    use kitgen::prelude::*;

    #[component(crate = kitgen)]
    pub fn label() -> Markup {
        html! { "admin" }
    }
}

mod consumer {
    use crate::admin::label as app_admin_label;
    use crate::app::label as app_label;
    use crate::slay::{Markup, Slot, component, html};

    #[component(crate = kitgen)]
    fn view_row(title: Slot<'_>, children: Markup) -> Markup {
        html! { (title) ":" (children) }
    }

    #[test]
    fn mixes_local_and_aliased_components_inside_prop_blocks() {
        let output = html! {
            view-row title={ app-admin-label; } { app-label; }
        };
        assert_eq!(output.into_string(), "admin:app");
    }

    #[test]
    fn cem_tag_resolves_from_bound_schema() {
        let _: Markup = html! { starter-notice { "Ready" } };
    }
}

mod private_binding {
    #[cfg(feature = "htmx")]
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, htmx);
    #[cfg(not(feature = "htmx"))]
    kitgen::bind_maud!(sofi_typed_maud_tests::ui);

    use crate::admin::label as app_admin_label;
    use crate::app::label as app_label;

    #[test]
    fn aliased_components_stay_distinct_in_same_scope() {
        let output = html! { app-label; app-admin-label; };
        assert_eq!(output.into_string(), "appadmin");
    }
}

#[test]
fn direct_template_supports_multiple_aliases() {
    use crate::admin::label as app_admin_label;
    use crate::app::label as app_label;
    let output = kitgen::maud_html! {
        sofi_typed_maud_tests::ui;
        app-admin-label;
        app-label;
    };
    assert_eq!(output.into_string(), "adminapp");
}
