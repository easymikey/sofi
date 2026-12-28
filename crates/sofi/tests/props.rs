//! The facade must be reachable from an integration target of the same package.
#![cfg(feature = "maud-macro")]

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    #[derive(Clone, Copy, sofi::Props)]
    struct MessageProps<'a> {
        text: &'a str,
    }

    #[sofi::component]
    fn message(props: MessageProps<'_>) -> maud::Markup {
        maud::html! { (props.text) }
    }

    fn render(value: &impl AsRef<str>) -> maud::Markup {
        maud::Render::render(&Message::new().text(value.as_ref()))
    }

    #[test]
    fn grouped_props_render_in_a_generic_caller() {
        let _: maud::Markup = render(&"hello");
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
    fn into_banner(props: IntoBannerProps<'_>) -> maud::Markup {
        let IntoBannerProps { title, subtitle, badge, note } = props;
        maud::PreEscaped(format!(
            "{title}|{badge}|{}|{}",
            subtitle.unwrap_or_default(),
            note.unwrap_or_default(),
        ))
    }

    #[test]
    fn prop_into_accepts_str_string_and_cow_on_grouped_props() {
        let borrowed = String::from("borrowed");
        let rendered = maud::Render::render(
            &IntoBanner::new()
                .title("literal")
                .subtitle(borrowed.as_str())
                .badge(String::from("owned"))
                .note(Cow::Borrowed("cow-borrowed")),
        );
        assert_eq!(rendered.into_string(), "literal|owned|borrowed|cow-borrowed");

        let cow_rendered = maud::Render::render(
            &IntoBanner::new()
                .title(Cow::Owned(String::from("cow-owned")))
                .subtitle_opt(Some(Cow::Borrowed("opt-cow")))
                .badge(borrowed.as_str())
                .note_opt(Some(String::from("opt-string"))),
        );
        assert_eq!(cow_rendered.into_string(), "cow-owned|borrowed|opt-cow|opt-string");
    }
}
