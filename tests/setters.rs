#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi_compile_tests::for_html::{
        button::{Html, SlButton, SlButtonVariant},
        reserved,
    };
    use sofi_test_common::fixture;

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
            r#"<form><sl-button variant="primary" disabled id="save">Save</sl-button></form>"#
        );
    }

    #[rstest]
    #[case::overwrite_in_place(
        SlButton::new().id("old").title("keep").attr("ID", "new"),
        SlButton::new().id("new").title("keep")
    )]
    #[case::remove_flag(
        SlButton::new().attr("DiSaBlEd", "").disabled(false),
        SlButton::new()
    )]
    #[case::merge_classes(
        SlButton::new().attr("CLASS", "a").add_class("b"),
        SlButton::new().attr("CLASS", "a b")
    )]
    fn matches_attribute_names_case_insensitively_for_ascii(
        #[case] actual: SlButton,
        #[case] expected: SlButton,
    ) {
        assert_eq!(actual, expected);
        assert_ne!(SlButton::new().attr("É", 1).attr("é", 2), SlButton::new().attr("É", 2));
    }

    #[test]
    fn numeric_setters_accept_integer_and_float_literals() {
        assert_eq!(
            SlButton::new().tab_index(42).to_string(),
            r#"<sl-button tab-index="42"></sl-button>"#
        );
        assert_eq!(
            SlButton::new().tab_index(3.5).to_string(),
            r#"<sl-button tab-index="3.5"></sl-button>"#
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
            r#"<sl-button aria-label="Save" aria-busy="true" data-id="7" hidden><span slot="prefix" style="display:contents">icon</span></sl-button>"#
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

    #[test]
    fn add_class_appends_trims_and_skips_empty() {
        assert_eq!(
            SlButton::new().add_class("  ").add_class(" primary ").to_string(),
            r#"<sl-button class="primary"></sl-button>"#,
        );
        assert_eq!(
            SlButton::new().class("btn").add_class("").add_class("primary").to_string(),
            r#"<sl-button class="btn primary"></sl-button>"#,
        );
        assert_eq!(
            SlButton::new().class("   ").add_class("primary").to_string(),
            r#"<sl-button class="primary"></sl-button>"#,
        );
        assert_eq!(
            SlButton::new().add_class("primary").class("override").to_string(),
            r#"<sl-button class="override"></sl-button>"#,
        );
    }

    #[rstest]
    #[case(-0.0, "0")]
    #[case(0.0, "0")]
    #[case(1e21, "1e+21")]
    #[case(1e-7, "1e-7")]
    #[case(f64::NAN, "NaN")]
    #[case(f64::INFINITY, "Infinity")]
    #[case(f64::NEG_INFINITY, "-Infinity")]
    fn numeric_setter_formats_js_edge_values(#[case] value: f64, #[case] expected: &str) {
        assert_eq!(
            SlButton::new().tab_index(value).to_string(),
            format!(r#"<sl-button tab-index="{expected}"></sl-button>"#),
        );
    }

    #[test]
    fn reserved_builder_helper_names_and_own_class_avoid_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("custom-elements.json");
        fixture::write(
            &manifest,
            r#"{"modules":[{"path":"el.js","declarations":[
            {"name":"XWidget","customElement":true,"tagName":"x-widget","attributes":[
                {"name":"class","type":{"text":"string"}},
                {"name":"map-if","type":{"text":"string"}},
                {"name":"add-class","type":{"text":"string"}}
            ]}]}]}"#,
        )
        .unwrap();
        let generated = sofi::html::Elements::new(&manifest).generate().unwrap().to_string();
        let normalized = generated.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(normalized.contains("pub fn class(self, class: impl OptStr) -> Self"));
        assert!(normalized.contains("pub fn map_if_2(self, map_if_2: impl OptStr) -> Self"));
        assert!(normalized.contains("pub fn add_class_2(self, add_class_2: impl OptStr) -> Self"));
        assert!(normalized.contains("__sofi_globals!( XWidget; opt_str : OptStr; text :"));
        assert!(normalized.contains("pub fn add_class(mut self, class : impl $opt_str) -> Self"));
        assert!(normalized.contains("pub fn map_if(self, condition : bool"));
        assert!(!normalized.contains("pub fn when("));
        assert!(!normalized.contains("pub fn when_some"));
    }

    #[test]
    fn map_if_and_option_setters_apply_conditionally() {
        let base = SlButton::new().id("go");
        let disabled = true;
        let active = true;
        let inactive = false;
        let built = base
            .clone()
            .map_if(disabled, |b| b.disabled(true))
            .map_if(false, |b| b.hidden(true))
            .title(Some("Tooltip"))
            .title(None::<&str>)
            .variant(Some(SlButtonVariant::Primary))
            .variant(None)
            .disabled(None)
            .tab_index(Some(5))
            .tab_index(None::<f64>)
            .tabindex(Some(0))
            .tabindex(None)
            .add_class(active.then_some("active"))
            .add_class(inactive.then_some("skipped"));
        assert_eq!(
            built.to_string(),
            r#"<sl-button id="go" disabled title="Tooltip" variant="primary" tab-index="5" tabindex="0" class="active"></sl-button>"#
        );
        assert_eq!(base.clone().map_if(false, |b| b.disabled(true)), base);
    }

    #[test]
    fn html_from_iter_handles_many_parts_and_escapes_utf8_text() {
        let parts = [
            Html::from("café & <tea> "),
            Html::from("'\"ok\"' "),
            SlButton::new().disabled(true).into(),
            Html::from(" финал"),
        ];
        let combined: Html = parts.into_iter().collect();
        assert_eq!(
            SlButton::new().children(combined).to_string(),
            "<sl-button>café &amp; &lt;tea&gt; &#39;&quot;ok&quot;&#39; <sl-button disabled></sl-button> финал</sl-button>",
        );
    }

    #[test]
    fn ssr_slots_and_cased_attributes_exclude_colliding_global_setters() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("custom-elements.json");
        fixture::write(
            &manifest,
            r#"{"modules":[{"path":"el.js","declarations":[{
                "name":"XSlot",
                "customElement":true,
                "tagName":"x-slot",
                "attributes":[
                    {"name":"Title","type":{"text":"string"}},
                    {"name":"Tabindex","type":{"text":"number"}}
                ],
                "slots":[
                    {"name":"id"},
                    {"name":"hidden"}
                ]
            }]}]}"#,
        )
        .unwrap();
        let generated = sofi::html::Elements::new(&manifest).generate().unwrap().to_string();
        assert!(syn::parse_str::<syn::File>(&generated).is_ok(), "{generated}");
        let (_, call) =
            generated.rsplit_once("__sofi_globals!(").expect("XSlot __sofi_globals! invocation");
        let (invocation, _) = call.split_once(");").expect("closing __sofi_globals!");
        let tokens: Vec<&str> = invocation
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
            .filter(|token| !token.is_empty())
            .collect();
        assert_eq!(tokens.first().copied(), Some("XSlot"), "{invocation}");
        assert!(tokens.contains(&"style"), "{invocation}");
        assert!(!tokens.contains(&"title"), "{invocation}");
        assert!(!tokens.contains(&"id"), "{invocation}");
        assert!(!tokens.contains(&"tabindex"), "{invocation}");
        assert!(!tokens.contains(&"hidden"), "{invocation}");
    }
}
