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
        scripts_shoelace, scripts_webawesome, shoelace, webawesome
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
        button, button_acme, clash, details, plain, raw, shoelace
    ], modules: [details_features, shoelace_split]);

    /// The readme example.
    pub mod readme {
        use super::shoelace;

        include!(concat!(env!("OUT_DIR"), "/readme/leptos.rs"));
    }

    #[cfg(test)]
    mod tests {
        use super::{button, raw};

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
        brace_names, button, button_acme, clash, details, plain, property, raw, shoelace, slot_and_property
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
