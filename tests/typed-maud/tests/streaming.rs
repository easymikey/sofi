//! Exercises the public, renamed runtime boundary from a Maud consumer.
#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, OnceCell},
        sync::atomic::Ordering,
    };

    use kitgen::prelude::*;

    mod ui {
        kitgen::bind_maud!(sofi_typed_maud_tests::library);
    }

    use kit::{
        card as kit_card, receive as kit_receive, record as kit_record, stamp as app_stamp,
        stamp as kit_stamp, summary as kit_summary,
    };

    mod kit {
        use kitgen::prelude::*;
        use std::{
            borrow::Cow,
            sync::atomic::{AtomicUsize, Ordering},
        };

        pub static DEFAULTS: AtomicUsize = AtomicUsize::new(0);
        pub struct Row(pub String);

        fn fallback() -> Row {
            DEFAULTS.fetch_add(1, Ordering::Relaxed);
            Row("default".into())
        }

        #[component]
        pub fn record<'a>(
            item: Row,
            label: &'a str,
            pair: Option<(&'a str, &'a str)>,
            note: Cow<'_, str>,
            icon: Slot<'_>,
            children: Markup,
            #[prop(default = fallback())] extra: Row,
        ) -> Markup {
            html! {
                (item.0) (label)
                @if let Some((a, b)) = pair { (a) (b) }
                (note) (icon) (children) (extra.0)
            }
        }

        #[derive(Props)]
        #[props(crate = kitgen)]
        pub struct SummaryProps {
            pub item: Row,
            #[prop(default = fallback())]
            pub extra: Row,
            pub optional: Option<Row>,
        }

        #[component(props, crate = kitgen)]
        pub fn summary(props: SummaryProps) -> Markup {
            html! { (props.item.0) (props.extra.0) @if let Some(row) = props.optional { (row.0) } }
        }

        #[component]
        pub fn title(#[prop(default = String::from("new"))] label: String) -> Markup {
            html! { (label) }
        }

        #[derive(Props)]
        #[props(crate = kitgen)]
        pub struct CardProps<'a> {
            pub title: &'a str,
            pub count: usize,
            pub class: Option<&'a str>,
            pub attrs: Attrs,
            pub probe: &'a dyn ToHtml,
        }

        #[component(crate = kitgen)]
        pub fn card(props: CardProps<'_>) -> impl ToHtml + '_ {
            html_lazy! {
                div class=[props.class] attrs=(props.attrs) {
                    h2 { (props.title) }
                    span { (display(props.count)) (props.probe) }
                }
            }
        }

        #[component]
        pub fn stamp(probe: &dyn Render) -> impl Render + '_ {
            html_lazy! { (probe) }
        }

        #[derive(Props)]
        #[props(crate = kitgen)]
        pub struct LabelProps<'a> {
            pub text: &'a std::cell::Cell<&'a str>,
        }

        #[component(crate = kitgen)]
        pub fn label(props: LabelProps<'_>) -> impl Render + '_ {
            html_lazy! { (props.text.get()) }
        }

        #[component]
        pub fn receive(children: Html, seen: &std::cell::Cell<usize>) -> Html {
            let body = children.into_string();
            seen.set(body.as_ptr().addr());
            Html::default()
        }
    }

    fn same_buffer(writes: &Cell<usize>) -> impl ToHtml + '_ {
        let destination = OnceCell::new();
        render_fn(move |buffer: &mut Output| {
            let address = std::ptr::from_mut(buffer).addr();
            assert_eq!(*destination.get_or_init(|| address), address);
            writes.set(writes.get() + 1);
        })
    }

    #[test]
    fn lazy_components_defer_each_write_to_the_enclosing_buffer() {
        let writes = Cell::new(0);
        let probe = same_buffer(&writes);
        let title = String::from("Tasks");
        let card = kit::Card::new().title(&title).count(3).class("active").probe(&probe);
        let stamp = kit::Stamp::new().probe(&probe);
        let label = &title;
        let target = &probe;
        let fragment = html_lazy! {
            kit-card.active title=(label) count=(3) probe=(target);
            kit-stamp probe=(target);
        };
        assert_eq!(writes.get(), 0);
        let _: Html = html! { (probe) (fragment) (fragment) (card) (stamp) };
        assert_eq!(writes.get(), 7);
    }

    #[test]
    fn stored_grouped_component_reads_borrowed_props_on_each_render() {
        let text = Cell::new("one");
        let label = kit::Label::new().text(&text);
        assert_eq!(html! { (label) }.into_string(), "one");
        text.set("two");
        assert_eq!(html! { (label) }.into_string(), "two");
    }

    #[test]
    fn local_children_reuse_owned_html_and_evaluate_fragments_once() {
        let seen = Cell::new(0);
        let child = html! { "owned" };
        let address = child.0.as_ptr().addr();
        let _: Html = html! { kit-receive seen=(&seen) children=(child); };
        assert_eq!(seen.get(), address);

        let child = html! { "slot" };
        let address = child.0.as_ptr().addr();
        let _: Html = html! { kit-receive seen=(&seen) children=(Slot::from(child)); };
        assert_eq!(seen.get(), address);

        let calls = Cell::new(0);
        let probe = render_fn(|_| calls.set(calls.get() + 1));
        let child = html_lazy! { (probe) };
        let _: Html = html! { kit-receive seen=(&seen) children=(child); };
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn lazy_native_values_keep_mauds_escaping_and_control_flow() {
        let value = String::from("a&\"<🦀>");
        let expected = html! { (value) (value) };
        let fragment = html_lazy! {
            @let count = 2;
            @for index in 0..count {
                @match index {
                    0 => (display(&value)),
                    _ => @if !value.is_empty() { (value) },
                }
            }
        };
        assert_eq!(html! { (fragment) }.into_string(), expected.into_string());
    }

    #[test]
    fn lazy_native_attributes_match_maud_for_present_and_absent_values() {
        for selected in [true, false] {
            let tooltip = selected.then_some("a&\"<🦀>");
            let expected = maud::html! {
                .base.active[selected].tail #item title=[tooltip] {
                    input value=@if selected { "yes" } @else { "no" } disabled[!selected];
                }
            };
            let fragment = html_lazy! {
                .base.active[selected].tail #item title=[tooltip] {
                    input value=@if selected { "yes" } @else { "no" } disabled[!selected];
                }
            };
            assert_eq!(html! { (fragment) }.into_string(), expected.into_string());
        }
    }

    #[test]
    fn nested_web_components_share_the_outer_writer_across_slots_and_loops() {
        use ui::{Html, display, html, html_lazy};

        let writes = Cell::new(0);
        let probe = same_buffer(&writes);
        let target = &probe;
        let fragment = html_lazy! {
            sl-card {
                span slot="header" { (display(1)) }
                @for index in 0..8 {
                    @let () = if index == 6 { break; };
                    @let () = if index == 2 { continue; };
                    @let __sofi_el = index;
                    sl-button {
                        @if __sofi_el % 2 == 0 { app-stamp probe=(target); }
                    }
                }
                sl-button slot="footer" { (target) }
            }
        };
        assert_eq!(writes.get(), 0);
        let _: Html = html! { (probe) sl-card { sl-button { (probe) } (fragment) (fragment) } };
        assert_eq!(writes.get(), 8);
    }

    fn fallible_children(label: Result<&str, u8>, probe: &dyn ToHtml) -> Result<Html, u8> {
        Ok(ui::html! {
            sl-card {
                @let text = label?;
                sl-button { (text) (probe) }
            }
        })
    }

    #[test]
    fn fallible_children_propagate_errors_to_the_template_caller() {
        let writes = Cell::new(0);
        let probe = render_fn(|_| writes.set(writes.get() + 1));
        assert_eq!(fallible_children(Err(7), &probe).unwrap_err(), 7);
        assert_eq!(writes.get(), 0);
        let _ = fallible_children(Ok("Save"), &probe).unwrap();
        assert_eq!(writes.get(), 1);
    }

    #[test]
    fn only_omitted_values_construct_defaults() {
        let label = String::from("borrowed");
        let item = kit::Row("item".into());
        let _unused = kit::Summary::new().item(kit::Row("unused".into()));
        let rendered = html! {
            kit-record item=(item) label=(&label) pair=(("a", "b")) note="x" icon="y"
                extra=(kit::Row("end".into())) {
                kit-summary item=(kit::Row("inner".into())) extra=(kit::Row("supplied".into()))
                    optional=[Some(kit::Row("optional".into()))];
            }
        };
        assert_eq!(rendered.into_string(), "itemborrowedabxyinnersuppliedoptionalend");
        assert_eq!(kit::DEFAULTS.load(Ordering::Relaxed), 0);
        let omitted = html! {
            kit-record item=(kit::Row("row".into())) label="" note="" icon="";
            kit-summary item=(kit::Row("item".into()));
        };
        assert_eq!(omitted.into_string(), "rowdefaultitemdefault");
        assert_eq!(kit::DEFAULTS.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn stored_cloneable_builders_can_render_repeatedly() {
        let title = kit::Title::new().label("chosen");
        assert_eq!(maud::html! { (&title) (&title) }.into_string(), "chosenchosen");
    }

    #[test]
    fn forwarded_attributes_and_children_use_the_enclosing_destination() {
        let writes = Cell::new(0);
        let probe = same_buffer(&writes);
        let mut calls = 0;
        let attrs = Attrs::new()
            .with("CLASS", Some("second".into()))
            .with("style", Some("color:red".into()))
            .with("data-id", Some("a&b".into()));
        let __sofi_attrs = "borrowed";
        let rendered = ui::html! {
            (probe)
            div.first.active[true].absent[false] #root style="display:block" title=(probe)
                attrs=({ calls += 1; &attrs }) {
                (probe)
                input disabled?[true] attrs=(&attrs) value=[Some(__sofi_attrs)];
                sl-button.extra style="padding:4px" attrs=({ calls += 1; &attrs }) { "Go" }
            }
        };
        assert_eq!(calls, 2);
        assert_eq!(writes.get(), 3);
        let html = rendered.into_string();
        assert_eq!(html.matches(" class=").count(), 3);
        assert!(
            html.contains(
                r#"class="first active second" id="root" style="display:block; color:red""#
            )
        );
        assert!(html.contains(r#"data-id="a&amp;b" disabled value="borrowed""#));
        assert!(
            html.contains(
                r#"<sl-button class="extra second" style="padding:4px; color:red" data-id="a&amp;b">Go</sl-button>"#
            ),
            "{html}"
        );
    }

    #[test]
    fn json_script_protects_raw_text_without_changing_json_data() {
        use serde_json::{Value, from_str, json};

        let value = json!({"danger": "</ScRiPt><!--<script><&>\"\\u003c", "number": 123});
        let input = value.to_string();
        let script = json_script(Some("x\"><img>"), &input);
        let rendered = html! { (script) }.into_string();
        let data = rendered
            .strip_prefix(r#"<script type="application/json" id="x&quot;&gt;&lt;img&gt;">"#)
            .unwrap();
        let payload = data.strip_suffix("</script>").unwrap();
        assert_eq!(payload, input.replace('<', "\\u003c"));
        assert_eq!(from_str::<Value>(payload).unwrap(), value);
    }
}
