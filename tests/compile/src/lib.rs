//! The code sofi generates, written by `build.rs` into `OUT_DIR` and compiled
//! here under the lints of this crate, which list what generated code trips.
//! `for_html` is always built; `for_maud`, `for_leptos` and `for_dioxus` are
//! behind the feature of their backend.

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
    generated!("for_html", files: [
        bare, button, css, deprecated, escaping, events, json, lion, material_web, names,
        properties, reserved, scripts_acme, scripts_dialog, scripts_material,
        scripts_shoelace, scripts_webawesome, shoelace, stripped_helpers, webawesome
    ], modules: [
        colliding_features, colliding_modules, details_features, details_split,
        keyword_features, keyword_modules
    ]);

    /// The readme example.
    #[expect(dead_code, reason = "the readme example is only compiled")]
    pub mod readme {
        use super::shoelace;

        include!(concat!(env!("OUT_DIR"), "/readme/html.rs"));
    }
}

/// The maud port.
#[cfg(feature = "maud")]
pub mod for_maud {
    generated!("for_maud", files: [button, button_acme, deprecated, shoelace],
        modules: [shoelace_split]);

    /// The readme example.
    #[expect(dead_code, reason = "the readme example is only compiled")]
    pub mod readme {
        use super::shoelace;

        include!(concat!(env!("OUT_DIR"), "/readme/maud.rs"));
    }
}

/// The leptos port.
#[cfg(feature = "leptos")]
pub mod for_leptos {
    generated!("for_leptos", files: [
        binding_locals, button, button_acme, clash, details, plain, raw, shoelace
    ], modules: [details_features, shoelace_split]);

    /// The readme example.
    pub mod readme {
        use super::shoelace;

        include!(concat!(env!("OUT_DIR"), "/readme/leptos.rs"));
    }

    #[cfg(test)]
    mod tests {
        use super::{button, raw};

        #[test]
        fn json_helpers_preserve_attribute_props() {
            use super::binding_locals::components::XInput;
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
    generated!("for_dioxus", files: [
        binding_locals, brace_names, button, button_acme, clash, details, plain, property, raw, shoelace,
        slot_and_property, stripped_helpers
    ], modules: [details_features, shoelace_split]);

    /// The readme example.
    pub mod readme {
        use super::shoelace;

        include!(concat!(env!("OUT_DIR"), "/readme/dioxus.rs"));
    }

    #[cfg(test)]
    mod tests {
        use super::{property, raw, slot_and_property};

        #[test]
        fn binding_locals_preserve_attribute_props() {
            use super::binding_locals::components::XInput;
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
            use super::stripped_helpers::components::{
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
