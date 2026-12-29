//! Public component APIs with an aliased Sofi dependency and independent kit bindings.

mod ui {
    #[cfg(feature = "htmx")]
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, htmx);
    #[cfg(not(feature = "htmx"))]
    kitgen::bind_maud!(sofi_typed_maud_tests::ui);
}

#[cfg(feature = "htmx")]
mod panel {
    kitgen::include_ui!(crate::panel, "/style_slot.rs", htmx);
}

#[cfg(feature = "htmx")]
mod ordinary_panel {
    kitgen::bind_maud!(crate::panel);
}

mod runtime_names {
    kitgen::include_ui!(crate::runtime_names, "/runtime_names.rs");
}

mod kit {
    use kitgen::prelude::*;

    pub use label as button;

    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct LabelProps<'a> {
        text: &'a str,
        class: Option<&'a str>,
        attrs: Attrs,
    }

    #[component(crate = kitgen)]
    pub fn label<'view>(props: LabelProps<'view>) -> Markup {
        html! { span class=[props.class] attrs=(props.attrs) { (props.text) } }
    }
}

mod store_kit {
    use kitgen::prelude::*;

    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct DocumentTableProps<'a> {
        query: &'a str,
    }

    #[component(crate = kitgen)]
    pub fn document_table(props: DocumentTableProps<'_>) -> Markup {
        html! { section data-query=(props.query) {} }
    }

    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct DangerButtonProps<'a> {
        label: &'a str,
        attrs: Attrs,
    }

    #[component(crate = kitgen)]
    pub fn danger_button(props: DangerButtonProps<'_>) -> Markup {
        html! { button attrs=(props.attrs) { (props.label) } }
    }
}

mod store_ui {
    use kitgen::prelude::*;

    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct SettingRowProps<'a> {
        title: &'a str,
        children: Markup,
    }

    #[component(crate = kitgen)]
    pub fn setting_row(props: SettingRowProps<'_>) -> Markup {
        html! { div { h2 { (props.title) } (props.children) } }
    }
}

#[cfg(test)]
mod local_tests {
    use crate::kit::label as kit_label;
    use crate::{
        store_kit::{
            danger_button as store_kit_danger_button, document_table as store_kit_document_table,
        },
        store_ui::setting_row as store_ui_setting_row,
    };
    use kitgen::prelude::*;

    #[test]
    fn local_import_accepts_native_and_rust_components_without_a_schema() {
        let _: Markup = html! {
            main data-view-id="1" hx-targt="ordinary" {
                kit-label text="Local" style={ color: "red"; };
                math { semantics { annotation-xml encoding="text/html" {} } }
                (maud::html! { raw-widget; })
            }
        };
        let _: Markup = kitgen::html! { kit-label text="Qualified"; };
    }

    #[cfg(feature = "htmx")]
    #[test]
    fn local_strict_mode_is_explicit() {
        let _: Markup = html! { htmx; kit-label text="Strict" hx-swap=(hx_swap!("delete")); };
    }

    #[test]
    fn multi_segment_local_components_render_with_unbound_html() {
        let rendered: Markup = html! {
            store-ui-setting-row title="Documents" {
                store-kit-document-table query="status:open";
                store-kit-danger-button label="Delete" data-confirm="true";
            }
        };
        assert_eq!(
            rendered.into_string(),
            r#"<div><h2>Documents</h2><section data-query="status:open"></section><button data-confirm="true">Delete</button></div>"#
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::kit::{button as kit_button, label as kit_label, label as widgets_label};
    use crate::ui::{Markup, Render, html};
    use crate::{
        store_kit::{
            danger_button as store_kit_danger_button, document_table as store_kit_document_table,
        },
        store_ui::setting_row as store_ui_setting_row,
    };
    use sofi_typed_maud_tests::ui::{UiButton, UiButtonVariant};

    #[test]
    fn generated_names_take_precedence_over_runtime_imports() {
        use crate::runtime_names::{Html, Markup, Output, PreEscaped, Slot, html};
        let _: Html = html! {
            (Markup::new()) (Slot::new()) (Output::new()) (PreEscaped::new())
            ui-markup; ui-slot; ui-output; ui-pre-escaped;
        };
    }

    #[test]
    fn flat_imports_select_the_bound_schema_and_borrowed_local_builder() {
        let title = String::from("Title");
        let _: Markup = html! {
            ui-button variant=(UiButtonVariant::Danger) {
                kit-label text=(&title) .first .second;
            }
        };
        let _: Markup = UiButton::new().label(title).render();
        let _: Markup = html! { kit-button text="Local"; };
        let _: Markup = html! { widgets-label text="Bound"; };
        let _: Markup = kitgen::html! { widgets-label text="Compatible"; };
        let _: Markup = kitgen::html! { kit-label text="Local" data-local; };
    }

    #[test]
    fn bound_macro_keeps_store_ui_and_store_kit_distinct_from_cem() {
        let rendered: Markup = html! {
            store-ui-setting-row title="Account" {
                ui-button { "Save" }
                store-kit-document-table query="active";
                store-kit-danger-button label="Delete" data-confirm="true";
            }
        };
        assert_eq!(
            rendered.into_string(),
            r#"<div><h2>Account</h2><ui-button>Save</ui-button><section data-query="active"></section><button data-confirm="true">Delete</button></div>"#
        );
    }

    #[cfg(feature = "htmx")]
    #[test]
    fn multiple_generated_events_share_one_validated_value() {
        use crate::ui::HxTriggers;
        use sofi_typed_maud_tests::library::SlButtonEvent;
        let triggers = HxTriggers::from_events([
            (SlButtonEvent::SlFocus, "once"),
            (SlButtonEvent::SlBlur, "delay:250ms"),
        ])
        .unwrap();
        assert_eq!(triggers.to_string(), "sl-focus once, sl-blur delay:250ms");
        let _: Markup = html! { ui-button hx-trigger=(triggers); };
        assert!(HxTriggers::from_events([("load", ""), ("click", "delay:soon")]).is_err());
        assert!(HxTriggers::from_events::<&str>([]).is_err());
    }
}

#[cfg(all(test, feature = "htmx"))]
mod panel_tests {
    #[test]
    fn ordinary_binding_keeps_the_kit_swap_builder() {
        use crate::ordinary_panel::{Markup, Render, html};
        use crate::panel::HxSwap;
        let _: Markup = HxSwap::new().render();
        let _: Markup = html! { x-panel hx-swap="anything"; };
    }

    #[test]
    fn strict_binding_keeps_the_generated_swap_and_exports_the_swap_macro() {
        use crate::panel::{HxSwap, Markup, Render, html, hx_swap};
        let _: Markup = HxSwap::new().render();
        let swap: kitgen::HxSwap = hx_swap!("delete");
        let _: Markup = html! {
            x-panel write-html="text" hx-swap="innerHTML";
            x-panel hx-swap=(swap.clone());
            x-panel hx-swap=[Some(swap)];
        };
    }
}
