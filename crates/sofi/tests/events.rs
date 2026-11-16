//! Own and inherited events with typed details.

#[cfg(test)]
mod tests {
    use sofi_compile_tests::for_html::events;

    use events::{
        ChangeDetail, Event, XEvents, XEventsEvent, XEventsSlInputDetail, XEventsSlPickDetail,
        XEventsSlSizeDetail,
    };

    #[test]
    fn generated_code_snapshot() {
        let fresh = sofi::html::Elements::new("tests/fixtures/events.json")
            .types("tests/fixtures/events")
            .generate()
            .map(|generated| generated.to_string())
            .unwrap_or_else(|errors| errors.to_string());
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
        let element = XEvents { label: Some("a&b".to_owned()), ..Default::default() };
        assert_eq!(element.to_string(), "<x-events label=\"a&amp;b\"></x-events>");
        let input = XEventsSlInputDetail { value: "v".to_owned(), checked: Some(true) };
        let change = ChangeDetail { value: "v".to_owned(), count: 1.0 };
        assert_eq!((input.checked, change.count), (Some(true), 1.0));
        assert_eq!(XEventsSlSizeDetail::Large.as_str(), "large");
        assert_eq!(XEventsSlPickDetail::Two.as_str(), "two");
    }
}
