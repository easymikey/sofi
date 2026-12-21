//! The code sofi generates, written by `build.rs` into `OUT_DIR` and compiled
//! here under the lints of this crate, which list what generated code trips.
//! `for_html` is always built; `for_maud`, `for_leptos` and `for_dioxus` are
//! behind the feature of their backend.

/// A Cargo-bundled, multi-library consumer.
#[cfg(feature = "bundle-assets")]
pub mod bundle_assets;

/// Includes the generated file of each name in `files` and the generated module
/// directory of each name in `modules`, as a module of that name.
macro_rules! generated {
    ($dir:literal, files: [$($file:ident),*], modules: [$($module:ident),*]) => {
        $(pub mod $file {
            include!(concat!(env!("OUT_DIR"), "/", $dir, "/", stringify!($file), ".rs"));
        })*
        $(pub mod $module {
            include!(concat!(env!("OUT_DIR"), "/", $dir, "/", stringify!($module), "/mod.rs"));
        })*
    };
}

/// The dependency-free HTML port.
pub mod for_html {
    /// A page fixture whose tags can also be inspected during unwinding, when
    /// `render_page` cannot return the head to its caller.
    #[cfg(feature = "real-kits")]
    pub mod scripts_shoelace {
        include!(concat!(env!("OUT_DIR"), "/for_html/scripts_shoelace.rs"));

        /// The tags currently registered on this thread, in page head order.
        pub fn current_tags() -> Vec<Tag> {
            Tag::with_rendered(|cell| {
                let bits = cell.get();
                Tag::ALL
                    .iter()
                    .copied()
                    .filter(|tag| {
                        let index = tag.index();
                        bits.get(index / 64).is_some_and(|word| word & (1_u64 << (index % 64)) != 0)
                    })
                    .collect()
            })
        }
    }

    generated!("for_html", files: [
        bare, button, button_serde, css, deprecated, escaping, events, json, names,
        properties, reserved, scripts_dialog, slot_entities, stripped_helpers
    ], modules: [
        colliding_features, colliding_modules, details_features, details_split,
        keyword_features, keyword_modules
    ]);
    #[cfg(feature = "real-kits")]
    generated!("for_html", files: [
        lion, material_web, scripts_acme, scripts_material, scripts_webawesome, shoelace, webawesome
    ], modules: []);
}

/// The maud port.
#[cfg(feature = "maud")]
pub mod for_maud {
    generated!("for_maud", files: [button, button_acme, deprecated], modules: []);
    #[cfg(feature = "real-kits")]
    generated!("for_maud", files: [shoelace], modules: [shoelace_split]);

    /// Generated files must work with `include!()` even when another item
    /// precedes them, and private generated items must not emit `dead_code`.
    #[cfg(feature = "real-kits")]
    #[deny(dead_code)]
    pub mod include_after_item {
        /// A preceding item to prove `include!()` needs no inner crate/module attributes.
        pub type PrecedingItem = crate::for_maud::button::SlButton;

        include!(concat!(env!("OUT_DIR"), "/for_maud/shoelace.rs"));
    }
}

/// The askama port.
#[cfg(feature = "askama")]
pub mod for_askama {
    generated!("for_askama", files: [button], modules: []);
    #[cfg(feature = "real-kits")]
    generated!("for_askama", files: [shoelace], modules: []);
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
macro_rules! generated_client {
    ($dir:literal) => {
        generated!($dir, files: [
            binary_tag, binding_locals, brace_names, button, button_acme, clash, details,
            dotted_tag, emoji_tag, keyword_tag, plain, property, raw, slot_and_property,
            slot_entities, stripped_helpers, unicode_tag
        ], modules: [details_features]);
        #[cfg(feature = "real-kits")]
        generated!($dir, files: [shoelace], modules: [shoelace_split]);
    };
}

/// The leptos port.
#[cfg(feature = "leptos")]
pub mod for_leptos {
    generated_client!("for_leptos");

    #[cfg(test)]
    mod tests {
        use crate::for_leptos::{button, raw};

        #[test]
        fn nullable_values_bind_to_optional_signals() {
            use crate::for_leptos::binding_locals::components::{
                XNullableTextProps, XOptionalFlagProps, XOptionalNumberProps,
            };
            use leptos::prelude::*;
            Owner::new().with(|| {
                let text = RwSignal::new(None::<String>);
                let number = RwSignal::new(Some(1.0));
                let flag = RwSignal::new(Some(false));
                assert_eq!(
                    XNullableTextProps::builder().bind_value(text).build().bind_value,
                    Some(text)
                );
                assert_eq!(
                    XOptionalNumberProps::builder().bind_value(number).build().bind_value,
                    Some(number)
                );
                assert_eq!(
                    XOptionalFlagProps::builder().bind_value(flag).build().bind_value,
                    Some(flag)
                );
            });
        }

        #[test]
        fn json_helpers_preserve_attribute_props() {
            use crate::for_leptos::binding_locals::components::XInput;
            use leptos::prelude::*;
            use std::collections::BTreeMap;
            Owner::new().with(|| {
                let groups = BTreeMap::from([("a\"b".to_owned(), vec!["c\nd".to_owned()])]);
                let _view = view! {
                    <XInput js_number=6.0 samples=vec![1.0, 2.0] write_json_str="kept" groups=groups/>
                };
            });
        }

        /// A literal union with characters HTML would escape.
        #[test]
        fn passes_raw_values() {
            assert_eq!(raw::XAMode::AB.as_str(), "a&<>\"b");
        }

        #[test]
        fn an_element_in_a_slot_carries_the_slot_itself() {
            use button::Slottable;
            let icon = button::SlButton::default();
            let button =
                button::SlButton { prefix: Some(icon.in_slot("prefix")), ..Default::default() };
            assert_eq!(
                button.to_string(),
                r#"<sl-button><sl-button slot="prefix"></sl-button></sl-button>"#
            );

            let button = button::SlButton {
                prefix: Some(button::Slotted::Markup("+".into())),
                ..Default::default()
            };
            assert_eq!(
                button.to_string(),
                r#"<sl-button><span slot="prefix" style="display:contents">+</span></sl-button>"#
            );
        }
    }
}

/// The dioxus port.
#[cfg(feature = "dioxus")]
pub mod for_dioxus {
    generated_client!("for_dioxus");

    #[cfg(test)]
    mod tests {
        use crate::for_dioxus::{property, raw, slot_and_property};

        fn rendered_tag(app: fn() -> dioxus::prelude::Element) -> Option<&'static str> {
            use dioxus::core::{DynamicNode, TemplateNode};
            use dioxus::prelude::*;
            let mut dom = VirtualDom::new(app);
            dom.rebuild_in_place();
            let app = dom.get_scope(ScopeId::APP)?.root_node();
            let [DynamicNode::Component(button)] = app.dynamic_nodes.as_ref() else {
                return None;
            };
            let node = button.mounted_scope(0, app, &dom)?.root_node();
            let [TemplateNode::Element { tag, .. }] = node.template.roots else {
                return None;
            };
            Some(tag)
        }

        #[test]
        fn numeric_segments_render_the_manifest_tag() {
            use crate::for_dioxus::binary_tag::components::SlButton as BinaryButton;
            use crate::for_dioxus::dotted_tag::components::SlButton as DottedButton;
            use dioxus::prelude::*;
            assert_eq!(rendered_tag(|| rsx! { BinaryButton {} }), Some("x-0b2"));
            assert_eq!(rendered_tag(|| rsx! { DottedButton {} }), Some("x-1.2"));
        }

        #[test]
        fn a_keyword_segment_renders_the_manifest_tag() {
            use crate::for_dioxus::keyword_tag::components::SlButton;
            use dioxus::prelude::*;
            assert_eq!(rendered_tag(|| rsx! { SlButton {} }), Some("x-box"));
        }

        #[test]
        fn decomposed_unicode_renders_the_original_codepoints() {
            use crate::for_dioxus::unicode_tag::components::SlButton;
            use dioxus::prelude::*;
            assert_eq!(rendered_tag(|| rsx! { SlButton {} }), Some("x-e\u{301}"));
        }

        #[test]
        fn a_tag_outside_rust_identifier_syntax_renders_verbatim() {
            use crate::for_dioxus::emoji_tag::components::SlButton;
            use dioxus::prelude::*;
            assert_eq!(rendered_tag(|| rsx! { SlButton {} }), Some("x-\u{1f600}"));
        }

        #[test]
        fn nullable_values_bind_to_optional_signals() {
            use crate::for_dioxus::binding_locals::components::{
                XNullableText, XOptionalFlag, XOptionalNumber,
            };
            use dioxus::prelude::*;
            let mut dom = VirtualDom::new(|| {
                let text = use_signal(|| None::<String>);
                let number = use_signal(|| Some(1.0));
                let flag = use_signal(|| Some(false));
                rsx! {
                    XNullableText { bind_value: text }
                    XOptionalNumber { bind_value: number }
                    XOptionalFlag { bind_value: flag }
                }
            });
            dom.rebuild_in_place();
        }

        #[test]
        fn binding_locals_preserve_attribute_props() {
            use crate::for_dioxus::binding_locals::components::XInput;
            use dioxus::core::{AttributeValue, Mutation};
            use dioxus::prelude::*;
            use std::collections::BTreeMap;
            let mut dom = VirtualDom::new(|| {
                let value = use_signal(|| 1.0);
                rsx! {
                    XInput {
                        use_hook: 0.0,
                        js_number: 6.0,
                        samples: vec![1.0, 2.0],
                        write_json_str: "kept",
                        groups: BTreeMap::from([("a\"b".to_owned(), vec!["c\nd".to_owned()])]),
                        use_signal: 0.0,
                        use_effect: 0.0,
                        use_reactive: 0.0,
                        use_callback: 0.0,
                        use_listeners: 0.0,
                        listen: 0.0,
                        set_properties: 0.0,
                        sofi_listeners: 1.0,
                        sofi_binding_host: 2.0,
                        sofi_read_value: 3.0,
                        sofi_sent: 4.0,
                        sofi_properties: 5.0,
                        bind_value: value,
                        on_input: move |_| {},
                        caption: "caption",
                    }
                }
            });
            let edits = dom.rebuild_to_vec().edits;
            for (name, expected) in [("write-json-str", "kept"), ("groups", r#"{"a\"b":["c\nd"]}"#)]
            {
                assert!(
                    edits.iter().any(|edit| matches!(edit,
                    Mutation::SetAttribute { name: attr, value: AttributeValue::Text(value), .. }
                    if *attr == name && value == expected)),
                    "{edits:?}"
                );
            }
        }

        #[test]
        fn stripped_names_resolve_alongside_their_framework_helpers() {
            use crate::for_dioxus::stripped_helpers::components::{
                MountedEvent, UiListeners, UiSentProperties, UiSized,
            };
            use dioxus::prelude::*;
            let mut dom = VirtualDom::new(|| {
                rsx! {
                    UiSized {}
                    MountedEvent {}
                    UiListeners {}
                    UiSentProperties { caption: "caption" }
                }
            });
            dom.rebuild_in_place();
        }

        #[test]
        fn native_render_accepts_string_properties_before_mount() {
            use dioxus::prelude::*;
            use property::components::XP;
            let mut dom = VirtualDom::new(|| rsx! { XP { value: "before mount" } });
            dom.rebuild_in_place();
        }

        #[test]
        fn a_property_named_like_a_slot_keeps_the_slot_field() {
            let element = slot_and_property::XS {
                trigger: Some(slot_and_property::Slotted::Markup("t".into())),
                ..Default::default()
            };
            assert_eq!(
                element.to_string(),
                r#"<x-s><span slot="trigger" style="display:contents">t</span></x-s>"#
            );
        }

        #[test]
        fn an_element_in_a_slot_carries_the_slot_itself() {
            use slot_and_property::Slottable;
            let element = slot_and_property::XS {
                trigger: Some(slot_and_property::XS::default().in_slot("trigger")),
                ..Default::default()
            };
            assert_eq!(element.to_string(), r#"<x-s><x-s slot="trigger"></x-s></x-s>"#);
        }

        /// A literal union with characters HTML would escape.
        #[test]
        fn passes_raw_values() {
            assert_eq!(raw::XAMode::AB.as_str(), "a&<>\"b");
        }
    }
}

#[cfg(test)]
mod slot_entity_tests {
    // Decode the fixture's two possible character references exactly once.
    fn slot_name(rendered: &str) -> Option<String> {
        let (_, value) = rendered.split_once(r#"slot=""#)?;
        let (name, _) = value.split_once('"')?;
        Some(name.replace("&lt;", "<").replace("&amp;", "&"))
    }

    #[test]
    fn setters_preserve_the_literal_slot_name() {
        use crate::for_html::slot_entities::XS;

        let element = XS::new().part_lt(XS::new());
        let markup = XS::new().part_lt_markup("text");
        assert_eq!(slot_name(&element.to_string()).as_deref(), Some("part&lt;"));
        assert_eq!(slot_name(&markup.to_string()).as_deref(), Some("part&lt;"));
        assert_eq!(element.part_lt_markup("text"), markup);
    }

    #[test]
    fn slot_and_attribute_setters_named_this_use_their_argument() {
        use crate::for_html::slot_entities::{XA, XS};

        let child = XA::new().this("value");
        assert_ne!(child, XA::new());
        assert_eq!(slot_name(&XS::new().this(child).to_string()).as_deref(), Some("this"));
    }

    #[cfg(feature = "dioxus")]
    #[test]
    fn fields_preserve_the_literal_slot_name() {
        use crate::for_dioxus::slot_entities::{Slotted, XS};

        let markup = XS { part_lt: Some(Slotted::Markup("text".into())), ..Default::default() };
        assert_eq!(slot_name(&markup.to_string()).as_deref(), Some("part&lt;"));
    }
}
