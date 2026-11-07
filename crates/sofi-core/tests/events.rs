#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Own and inherited events with typed details.

#[path = "generated/events.rs"] pub mod events;

use events::{
    ChangeDetail,
    Event,
    XEvents,
    XEventsEvent,
    XEventsSlInputDetail,
    XEventsSlPickDetail,
    XEventsSlSizeDetail,
};

const FIXTURE: &str = include_str!("fixtures/events.json");
const PACKAGE: &str = "tests/fixtures/events";

#[test]
fn checked_in_file_is_current() {
    let fresh = sofi_core::generate(
        FIXTURE,
        "tests/fixtures/events.json",
        Some(PACKAGE.as_ref()),
    )
    .unwrap_or_else(|error| error.to_string());
    assert_eq!(fresh, include_str!("generated/events.rs"));
}

#[test]
fn lists_events_and_detail_types() {
    let event = |name, ty, description| Event {
        name,
        ty,
        description,
    };
    assert_eq!(
        XEvents::EVENTS,
        &[
            event("sl-blur", "FocusEvent", "Own blur."),
            event(
                "sl-input",
                "CustomEvent<{ value: string; checked?: boolean }>",
                ""
            ),
            event("change:value", "CustomEvent<ChangeDetail>", ""),
            event("sl-click", "MouseEvent", ""),
            event("sl-ready", "", ""),
            event("sl-size", "CustomEvent<'small' | 'large'>", ""),
            event("sl-pick", "CustomEvent<'one'> | CustomEvent<'two'>", ""),
            event(
                "sl-after-show",
                "CustomEvent<Record<PropertyKey, never>>",
                "Inherited."
            ),
        ]
    );
    assert_eq!(XEventsEvent::ChangeValue.as_str(), "change:value");
    assert_eq!(XEventsEvent::SlAfterShow.as_str(), "sl-after-show");
    let element = XEvents {
        label: Some("a&b".to_owned()),
        ..Default::default()
    };
    assert_eq!(
        element.to_string(),
        "<x-events label=\"a&amp;b\"></x-events>"
    );
    let input = XEventsSlInputDetail {
        value: "v".to_owned(),
        checked: Some(true),
    };
    let change = ChangeDetail {
        value: "v".to_owned(),
        count: 1.0,
    };
    assert_eq!((input.checked, change.count), (Some(true), 1.0));
    assert_eq!(XEventsSlSizeDetail::Large.as_str(), "large");
    assert_eq!(XEventsSlPickDetail::Two.as_str(), "two");
}
