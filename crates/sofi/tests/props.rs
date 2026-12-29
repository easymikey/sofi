//! The facade must be reachable from an integration target of the same package.
#![cfg(any(feature = "maud-macro", feature = "maud-0-28"))]

#[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
extern crate maud_028 as maud;

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use sofi::Markup;
    #[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
    use sofi::components::render_fn;

    struct Row(String);

    #[sofi::component]
    fn item<'a>(row: Row, pair: Option<(&'a str, &'a str)>) -> Markup {
        let (first, last) = pair.unwrap_or_default();
        let mut body = row.0;
        body += first;
        body += last;
        markup(&body)
    }

    #[derive(sofi::Props)]
    struct SummaryProps {
        row: Row,
        #[prop(default = Row(String::from("none")))]
        fallback: Row,
    }

    #[sofi::component]
    fn summary(props: SummaryProps) -> Markup {
        let mut body = props.row.0;
        body += &props.fallback.0;
        markup(&body)
    }

    #[sofi::component]
    fn destructured_summary(SummaryProps { row, fallback }: SummaryProps) -> Markup {
        let mut body = row.0;
        body += &fallback.0;
        markup(&body)
    }

    #[test]
    fn both_component_styles_consume_owned_rows() {
        let text = String::from("b");
        let item = Item::new().row(Row(String::from("a"))).pair((&text, "c"));
        let body = item.__sofi_into_render(&mut String::new());
        let summary_el = summary().row(Row(body.into_string()));
        assert_eq!(summary_el.__sofi_into_render(&mut String::new()).into_string(), "abcnone");

        let destructured =
            destructured_summary().row(Row(String::from("x"))).fallback(Row(String::from("y")));
        assert_eq!(destructured.__sofi_into_render(&mut String::new()).into_string(), "xy");
    }

    #[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
    #[sofi::component]
    fn lazy_label<'a>(label: &'a str, class: Option<&'a str>, row: Row) -> impl maud::ToHtml + 'a {
        let class = class.unwrap_or_default();
        let Row(value) = row;
        render_fn(move |out| out.push(format_args!("{label}{class}{value}")))
    }

    #[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
    fn write_row(output: &mut maud::Output, label: &str, index: usize) {
        let item = LazyLabel::new().class("number").label(label).row(Row(index.to_string()));
        output.push(item.__sofi_into_render(&mut String::new()));
    }

    #[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
    #[test]
    fn lazy_tags_rebuild_non_clone_inputs_on_each_render() {
        use maud::ToHtml as _;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = AtomicUsize::new(0);
        let label = String::from("row");
        let next = || calls.fetch_add(1, Ordering::Relaxed);
        let fragment = render_fn(|out| write_row(out, &label, next()));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert_eq!(fragment.to_html().into_string(), "rownumber0");
        assert_eq!(fragment.to_html().into_string(), "rownumber1");
    }

    #[cfg(any(not(feature = "maud-0-28"), feature = "maud-0-27"))]
    fn markup(value: &impl maud::Render) -> Markup {
        value.render()
    }

    #[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
    fn markup(value: &impl maud::ToHtml) -> Markup {
        value.to_html()
    }

    #[derive(Clone, Copy, sofi::Props)]
    struct MessageProps<'a> {
        text: &'a str,
    }

    #[sofi::component]
    fn message(props: MessageProps<'_>) -> Markup {
        markup(&props.text)
    }

    fn render(value: &impl AsRef<str>) -> Markup {
        markup(&Message::new().text(value.as_ref()))
    }

    #[test]
    fn grouped_props_render_in_a_generic_caller() {
        assert_eq!(render(&"hello").into_string(), "hello");
    }

    #[derive(sofi::Props)]
    struct IntoBannerProps<'a> {
        #[prop(into)]
        title: String,
        #[prop(into)]
        subtitle: Option<String>,
        #[prop(into)]
        badge: Cow<'a, str>,
        #[prop(into)]
        note: Option<Cow<'a, str>>,
    }

    #[sofi::component]
    fn into_banner(props: IntoBannerProps<'_>) -> Markup {
        let IntoBannerProps { title, subtitle, badge, note } = props;
        markup(&format!(
            "{title}|{badge}|{}|{}",
            subtitle.unwrap_or_default(),
            note.unwrap_or_default(),
        ))
    }

    #[test]
    fn prop_into_accepts_str_string_and_cow_on_grouped_props() {
        let borrowed = String::from("borrowed");
        let rendered = markup(
            &IntoBanner::new()
                .title("literal")
                .subtitle(borrowed.as_str())
                .badge(String::from("owned"))
                .note(Cow::Borrowed("cow-borrowed")),
        );
        assert_eq!(rendered.into_string(), "literal|owned|borrowed|cow-borrowed");

        let cow_rendered = markup(
            &IntoBanner::new()
                .title(Cow::Owned(String::from("cow-owned")))
                .subtitle_opt(Some(Cow::Borrowed("opt-cow")))
                .badge(borrowed.as_str())
                .note_opt(Some(String::from("opt-string"))),
        );
        assert_eq!(cow_rendered.into_string(), "cow-owned|borrowed|opt-cow|opt-string");
    }
}
