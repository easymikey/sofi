//! The code sofi generates, written by `build.rs` into `OUT_DIR` and compiled
//! here under the lints of this crate, which list what generated code trips.

/// A Cargo-bundled, multi-library consumer.
#[cfg(feature = "bundle-assets")]
pub mod bundle_assets;

/// Includes each generated file as a module of the same name.
macro_rules! generated {
    ([$($file:ident),*]) => {
        $(pub mod $file {
            include!(concat!(env!("OUT_DIR"), "/for_maud/", stringify!($file), ".rs"));
        })*
    };
}

/// Generated Maud bindings for the integration and compiler tests.
pub mod for_maud {
    generated!([
        tag_map,
        scripts_dialog,
        bare,
        button,
        colliding_traits,
        css,
        deprecated,
        escaping,
        events,
        json,
        literal_tags,
        names,
        numeric_json,
        properties,
        reserved,
        slot_and_property,
        slot_entities,
        stripped_helpers
    ]);
    #[cfg(feature = "real-kits")]
    generated!([lion, material_web, webawesome]);

    /// Generated files must work with `include!()` even when another item
    /// precedes them, and private generated items must not emit `dead_code`.
    #[cfg(feature = "real-kits")]
    #[deny(dead_code)]
    pub mod shoelace {
        /// A preceding item to prove `include!()` needs no inner crate/module attributes.
        pub type PrecedingItem = crate::for_maud::button::SlButton;

        include!(concat!(env!("OUT_DIR"), "/for_maud/shoelace.rs"));
    }
}

#[cfg(test)]
mod slot_entity_tests {
    use crate::for_maud::slot_entities::{XA, XS};

    #[test]
    fn a_property_named_like_a_slot_keeps_both_slot_setters() {
        use crate::for_maud::slot_and_property::XS as WithProperty;

        let element = WithProperty::new().trigger(WithProperty::new());
        let markup = WithProperty::new().trigger_markup("text");
        assert_ne!(element, WithProperty::new());
        assert_ne!(markup, WithProperty::new());
        assert_eq!(element.trigger_markup("text"), markup);
    }

    // Decode the fixture's two possible character references exactly once.
    fn slot_name(rendered: &str) -> Option<String> {
        let (_, value) = rendered.split_once(r#"slot=""#)?;
        let (name, _) = value.split_once('"')?;
        Some(name.replace("&lt;", "<").replace("&amp;", "&"))
    }

    #[test]
    fn setters_preserve_the_literal_slot_name() {
        let element = XS::new().part_lt(XS::new());
        let markup = XS::new().part_lt_markup("text");
        assert_eq!(slot_name(&element.to_string()).as_deref(), Some("part&lt;"));
        assert_eq!(slot_name(&markup.to_string()).as_deref(), Some("part&lt;"));
        assert_eq!(element.part_lt_markup("text"), markup);
    }

    #[test]
    fn slot_and_attribute_setters_named_this_use_their_argument() {
        let child = XA::new().this("value");
        assert_ne!(child, XA::new());
        assert_eq!(slot_name(&XS::new().this(child).to_string()).as_deref(), Some("this"));
    }
}

#[cfg(test)]
mod declaration_tests {
    #[test]
    fn declaration_widgets_accept_renderable_children_and_writable_members() {
        use crate::for_maud::tag_map::XWidget;
        let widget = XWidget::new().label("Hi");
        let body = maud::html! { span { "Save" } };
        assert_ne!(widget.clone().children(body), widget);
        let configured = XWidget::new().disabled(true).open(true).checked(true).level(2.0);
        assert_ne!(configured, XWidget::new());
    }

    #[test]
    fn inline_output_matches_builder_children() {
        use crate::for_maud::tag_map::{__SofiElement, XWidget};
        let widget = XWidget::new().label("Hi");
        let body = maud::html! { span { "Save" } };
        let mut output = String::new();
        widget.__sofi_append_open(&mut output);
        maud::Render::render_to(&body, &mut output);
        XWidget::__sofi_append_close(&mut output);
        assert_eq!(output, widget.children(body).to_string());
    }

    #[test]
    fn tag_maps_generate_typed_maud_bindings_without_a_cem() {
        use crate::for_maud::tag_map::{
            Tone, XField, XPicker, XPickerPickedDetail, XPickerPickerCommitDetail,
        };
        let detail = XPickerPickedDetail { value: "A&B".into() };
        let commit = XPickerPickerCommitDetail { index: 2.0 };
        assert_eq!(commit.index, 2.0);
        let picker = XPicker::new().disabled(true).tone(Tone::Light).label(detail.value);
        assert_eq!(picker, XPicker::new().disabled(true).tone(Tone::Light).label("A&B"));
        assert_ne!(XField::new().disabled(true), XField::new());
        assert_eq!(XPicker::EVENT_X_PICKED, "x-picked");
        assert_eq!(XPicker::EVENT_PICKER_COMMIT, "picker-commit");
    }
}
