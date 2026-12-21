#[cfg(test)]
mod tests {
    use sofi_compile_tests::for_html::events;
    use sofi_test_common::fixture;

    use events::{
        ChangeDetail, Event, XEvents, XEventsEvent, XEventsSlInputDetail, XEventsSlPickDetail,
        XEventsSlSizeDetail,
    };

    #[test]
    fn generated_code_snapshot() {
        let fresh = crate::support::code(
            &sofi::html::Elements::new("fixtures/events.json").types("fixtures/events").meta(true),
        );
        insta::assert_snapshot!("events", fresh);
    }

    #[test]
    fn lists_events_and_detail_types() {
        let event = |name, ty, description| Event { name, ty, description };
        assert_eq!(
            XEvents::EVENTS,
            &[
                event("sl-blur", "FocusEvent", "Own blur."),
                event("sl-input", "CustomEvent<{ value: string; checked?: boolean }>", ""),
                event("change:value", "CustomEvent<ChangeDetail>", ""),
                event("sl-click", "MouseEvent", ""),
                event("sl-ready", "", ""),
                event("sl-size", "CustomEvent<'small' | 'large'>", ""),
                event("sl-pick", "CustomEvent<'one'> | CustomEvent<'two'>", ""),
                event("sl-after-show", "CustomEvent<Record<PropertyKey, never>>", "Inherited."),
            ]
        );
        assert_eq!(XEventsEvent::ChangeValue.as_str(), "change:value");
        assert_eq!(XEventsEvent::SlAfterShow.as_str(), "sl-after-show");
        let element = XEvents::new().label("a&b");
        assert_eq!(element.to_string(), "<x-events label=\"a&amp;b\"></x-events>");
        let input = XEventsSlInputDetail { value: "v".to_owned(), checked: Some(true) };
        let change = ChangeDetail { value: "v".to_owned(), count: 1.0 };
        assert_eq!((input.checked, change.count), (Some(true), 1.0));
        assert_eq!(XEventsSlSizeDetail::Large.as_str(), "large");
        assert_eq!(XEventsSlPickDetail::Two.as_str(), "two");
    }

    #[test]
    fn shortens_detail_names_in_event_order() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("custom-elements.json");
        fixture::write(
            &manifest,
            r#"{"modules": [{"path": "ui-list.js", "declarations": [{
                "name": "List", "customElement": true, "tagName": "ui-list", "events": [
                    {"name": "select", "type": {"text": "CustomEvent<{ index: number }>"}},
                    {"name": "ui-select", "type": {"text": "CustomEvent<{ value: string }>"}},
                    {"name": "pick", "type": {"text": "CustomEvent<[{ index: number }, string]>"}},
                    {"name": "ui-pick", "type": {"text": "CustomEvent<[{ value: string }, { checked: boolean }]>"}},
                    {"name": "focus", "type": {"text": "CustomEvent<Record<string, { index: number }>>"}},
                    {"name": "ui-focus", "type": {"text": "CustomEvent<Record<string, { value: string }>>"}},
                    {"name": "ui-open", "type": {"text": "CustomEvent<{ modal: boolean }>"}}
                ]
            }]}]}"#,
        )
        .unwrap();

        let generated = sofi::html::Elements::new(&manifest).generate().unwrap().to_string();
        assert!(generated.contains("pub struct UiListSelectDetail {\n    pub index: f64,"));
        assert!(generated.contains("pub struct UiListUiSelectDetail {\n    pub value: String,"));
        assert!(generated.contains("pub struct UiListPickDetail1 {\n    pub index: f64,"));
        assert!(generated.contains("pub struct UiListUiPickDetail1 {\n    pub value: String,"));
        assert!(generated.contains("pub struct UiListUiPickDetail2 {\n    pub checked: bool,"));
        assert!(generated.contains("pub struct UiListFocusDetailValue {\n    pub index: f64,"));
        assert!(
            generated.contains("pub struct UiListUiFocusDetailValue {\n    pub value: String,")
        );
        assert!(generated.contains("pub struct UiListOpenDetail {\n    pub modal: bool,"));
    }

    #[rstest::rstest]
    #[case::conditional_detail("CustomEvent<NonNull<'a' | 'b' | null>>", "pub enum NonNullAbNull")]
    #[case::quote_parity_host(
        r#"CustomEvent<"a'b" | function>"#,
        r#"ty: "CustomEvent<\"a'b\" | function>""#
    )]
    fn event_details_support_conditionals_and_quoted_host_unions(
        #[case] event_ty: &str,
        #[case] expected: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        fixture::write(
            dir.path().join("x.d.ts"),
            "export type NonNull<T> = T extends null ? never : T;\n",
        )
        .unwrap();
        let manifest = serde_json::json!({"modules":[{"path":"x.js","declarations":[{
            "name":"X","customElement":true,"tagName":"x-e",
            "events":[{"name":"events-detail","type":{"text":event_ty}}]
        }]}]});
        let path = dir.path().join("custom-elements.json");
        fixture::write(&path, manifest.to_string()).unwrap();
        let generated = sofi::html::Elements::new(&path).meta(true).generate().unwrap().to_string();
        assert!(generated.contains(expected), "missing `{expected}` in:\n{generated}");
    }

    #[test]
    fn hx_trigger_helpers_format_event_names_and_modifiers() {
        let el = XEvents::new().hx_trigger(XEventsEvent::SlBlur);
        assert_eq!(el.to_string(), r#"<x-events hx-trigger="sl-blur"></x-events>"#);

        let modified = XEvents::new()
            .hx_trigger_with(XEventsEvent::SlInput, "changed delay:300ms")
            .hx_trigger_with(XEventsEvent::ChangeValue, "once");
        assert_eq!(modified.to_string(), r#"<x-events hx-trigger="change:value once"></x-events>"#);
    }
}
