//! The generated element structs: `new()`, one setter per field,
//! `__sofi_globals!` for the HTML global attributes, and the names setters
//! leave to traits.

use sofi_compile_tests::for_html::button;
use sofi_compile_tests::for_html::reserved;

use button::{Html, SlButton, SlButtonVariant};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setters_chain_into_markup() {
        let busy = true;
        let save = SlButton::new()
            .variant(SlButtonVariant::Primary)
            .disabled(busy)
            .id("save")
            .children("Save");
        assert_eq!(
            format!("<form>{save}</form>"),
            r#"<form><sl-button disabled variant="primary" id="save">Save</sl-button></form>"#
        );
    }

    #[test]
    fn new_equals_default() {
        assert_eq!(SlButton::new(), SlButton::default());
    }

    #[test]
    fn fields_stay_public_for_an_option() {
        let maybe_label = Some("Go".to_owned());
        let button = SlButton { label: maybe_label, ..SlButton::new().disabled(true) };
        assert_eq!(button.to_string(), r#"<sl-button label="Go" disabled></sl-button>"#);
    }

    #[test]
    fn pair_setters_append_and_slots_set() {
        let button = SlButton::new()
            .aria("label", "Save")
            .aria("busy", "true")
            .data("id", "7")
            .hidden(true)
            .prefix_markup("icon");
        assert_eq!(
            button.to_string(),
            r#"<sl-button hidden aria-label="Save" aria-busy="true" data-id="7"><span slot="prefix" style="display:contents">icon</span></sl-button>"#
        );
    }

    #[test]
    fn reserved_names_take_a_suffix() {
        let tabs = reserved::XTabs::new().new_2("a").clone_2("b").into_2("c").to_string_2("d");
        assert_eq!(
            tabs.to_string(),
            r#"<x-tabs new="a" clone="b" into="c" to-string="d"></x-tabs>"#
        );
    }

    #[test]
    fn elements_nest_and_mix_with_text() {
        let badge = SlButton::new().disabled(true).children("3");
        let outer = SlButton::new().children([Html::from("Inbox <"), badge.clone().into()]);
        assert_eq!(
            outer.to_string(),
            "<sl-button>Inbox &lt;<sl-button disabled>3</sl-button></sl-button>"
        );
        assert_eq!(
            SlButton::new().children(badge.clone()).to_string(),
            "<sl-button><sl-button disabled>3</sl-button></sl-button>"
        );
        assert_eq!(
            SlButton::new().children([badge.clone(), badge]).to_string(),
            "<sl-button><sl-button disabled>3</sl-button><sl-button disabled>3</sl-button></sl-button>"
        );
    }

    #[test]
    fn no_parts_is_the_default_content() {
        assert_eq!(Html::from(<[Html; 0]>::default()), Html::default());
        assert_eq!(Html::from([Html::from("a")]), Html::from("a"));
    }

    #[test]
    fn an_attribute_named_default_gets_a_numbered_setter() {
        let tabs = reserved::XTabs::new().default_2("a");
        assert_eq!(tabs.to_string(), r#"<x-tabs default="a"></x-tabs>"#);
    }

    #[test]
    fn pair_names_that_inject_attributes_are_not_written() {
        let button = SlButton::new()
            .data("x onfocus", "alert(1)")
            .aria("a\"b", "c")
            .extra("x><img", "d")
            .data("id", "7");
        assert_eq!(button.to_string(), r#"<sl-button data-id="7"></sl-button>"#);
    }
}
