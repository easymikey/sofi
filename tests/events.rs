#[cfg(test)]
mod tests {
    use events::{
        ChangeDetail, XEvents, XEventsEvent, XEventsSlInputDetail, XEventsSlPickDetail,
        XEventsSlSizeDetail,
    };
    use sofi_compile_tests::for_maud::events;
    use sofi_test_common::fixture;

    #[test]
    fn generated_code_snapshot() {
        let fresh = crate::support::code(
            &sofi::maud::Elements::new("fixtures/events.json").types("fixtures/events"),
        );
        insta::assert_snapshot!("events", fresh);
    }

    #[test]
    fn lists_events_and_detail_types() {
        assert_eq!(XEvents::EVENT_SL_BLUR, "sl-blur");
        assert_eq!(XEvents::EVENT_CHANGE_VALUE, "change:value");
        assert_eq!(XEvents::EVENT_SL_AFTER_SHOW, "sl-after-show");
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

        let generated = sofi::maud::Elements::new(&manifest).generate().unwrap().to_string();
        crate::support::assert_fields(
            &generated,
            &[
                ("UiListSelectDetail", "index", "f64"),
                ("UiListUiSelectDetail", "value", "String"),
                ("UiListPickDetail1", "index", "f64"),
                ("UiListUiPickDetail1", "value", "String"),
                ("UiListUiPickDetail2", "checked", "bool"),
                ("UiListFocusDetailValue", "index", "f64"),
                ("UiListUiFocusDetailValue", "value", "String"),
                ("UiListOpenDetail", "modal", "bool"),
            ],
        );
    }

    #[rstest::rstest]
    #[case::conditional_detail("CustomEvent<NonNull<'a' | 'b' | null>>", "pub enum NonNullAbNull")]
    #[case::quote_parity_host(r#"CustomEvent<"a'b" | function>"#, "pub const EVENT_EVENTS_DETAIL")]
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
        let generated = sofi::maud::Elements::new(&path).generate().unwrap().to_string();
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
