use sofi_compile_tests::for_html::button;
use sofi_compile_tests::for_html::reserved;

use button::{Html, SlButton, SlButtonVariant};

#[cfg(test)]
mod tests {
    use rstest::rstest;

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

    #[rstest]
    #[case::reserved(
        reserved::XTabs::new().new_2("a").clone_2("b").into_2("c").to_string_2("d"),
        r#"<x-tabs new="a" clone="b" into="c" to-string="d"></x-tabs>"#
    )]
    #[case::default(reserved::XTabs::new().default_2("a"), r#"<x-tabs default="a"></x-tabs>"#)]
    fn reserved_names_take_a_suffix(#[case] tabs: reserved::XTabs, #[case] expected: &str) {
        assert_eq!(tabs.to_string(), expected);
    }

    #[rstest]
    #[case(reserved::XTabsValue::Other, "other")]
    #[case(reserved::XTabsValue::OtherValue, "other-value")]
    #[case(reserved::XTabsValue::OtherValue2, "other-value2")]
    #[case(reserved::XTabsValue::OtherValue3("future".into()), "future")]
    fn literal_union_keeps_known_and_unknown_values_distinct(
        #[case] variant: reserved::XTabsValue,
        #[case] expected: &str,
    ) {
        assert_eq!(variant.as_str(), expected);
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
    fn pair_names_that_inject_attributes_are_not_written() {
        let button = SlButton::new()
            .data("x onfocus", "alert(1)")
            .aria("a\"b", "c")
            .extra("x><img", "d")
            .data("id", "7");
        assert_eq!(button.to_string(), r#"<sl-button data-id="7"></sl-button>"#);
    }

    #[test]
    fn braces_in_pair_names_are_written_as_plain_text() {
        let button = SlButton::new().data("{1+1}", "{x}").extra("{y}", "z");
        assert_eq!(button.to_string(), r#"<sl-button data-{1+1}="{x}" {y}="z"></sl-button>"#);
    }
}
