//! Shared props use the same typed setters on both Maud versions.
#![cfg(any(feature = "maud-macro", feature = "maud-0-28"))]

#[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
extern crate maud_028 as maud;

#[cfg(test)]
mod tests {
    use sofi::prelude::*;

    #[cfg(any(not(feature = "maud-0-28"), feature = "maud-0-27"))]
    fn markup(value: &impl ToHtml) -> Html {
        value.render()
    }

    #[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
    fn markup(value: &impl ToHtml) -> Html {
        value.to_html()
    }

    struct Payload(String);

    #[derive(Props)]
    struct ButtonProps<'a> {
        label: &'a str,
        payload: Payload,
        class: Option<&'a str>,
    }

    #[component]
    fn button(props: &ButtonProps<'_>) -> Html {
        let class = props.class.unwrap_or_default();
        markup(&format_args!("{}{}{class}", props.label, props.payload.0))
    }

    #[component]
    fn lazy_button<'p>(props: &'p ButtonProps<'_>) -> impl ToHtml + 'p {
        props.payload.0.as_str()
    }

    #[test]
    fn builders_lend_non_clone_values_and_joined_classes_to_the_renderer() {
        let label = String::from("Save");
        let builder = button()
            .label(&label)
            .payload(Payload(String::from(":")))
            .class("primary")
            .class("active");
        let output = builder.__sofi_into_render(&mut String::new());
        assert_eq!(output.into_string(), "Save:primary active");
    }

    #[test]
    fn lazy_result_can_borrow_owned_fields_on_each_write() {
        let label = String::from("Save");
        let builder = LazyButton::new().label(&label).payload(Payload(String::from("draft")));
        let mut class = String::new();
        let result = builder.__sofi_into_render(&mut class);
        assert_eq!(markup(&result).into_string(), "draft");
        assert_eq!(markup(&result).into_string(), "draft");
    }

    #[derive(Props)]
    struct Caption {
        text: String,
    }

    #[component(props)]
    fn app_caption(input: &Caption) -> Html {
        markup(&input.text)
    }

    #[test]
    fn explicit_grouping_supports_standalone_builders_without_a_props_lifetime() {
        let caption = AppCaption::new().text("OK");
        assert_eq!(markup(&caption).into_string(), "OK");
    }

    #[component]
    fn by_value(props: ButtonProps<'_>) -> Html {
        let Payload(text) = props.payload;
        markup(&text)
    }

    #[component]
    fn by_pattern(ButtonProps { payload: Payload(text), .. }: ButtonProps<'_>) -> Html {
        markup(&text)
    }

    #[component]
    fn short_form(item: &ButtonProps<'_>) -> Html {
        markup(&item.label)
    }

    #[test]
    fn existing_owned_groups_and_single_positional_references_keep_their_setters() {
        let item = ButtonProps { label: "a", payload: Payload(String::new()), class: None };
        assert_eq!(markup(&short_form().item(&item)).into_string(), "a");
        let value = by_value().label("b").payload(Payload(String::from("first")));
        let pattern = by_pattern().label("c").payload(Payload(String::from("second")));
        assert_eq!(value.__sofi_into_render(&mut String::new()).into_string(), "first");
        assert_eq!(pattern.__sofi_into_render(&mut String::new()).into_string(), "second");
    }

    // Maud's template macros require a dependency named `maud`, not `maud_028`.
    #[cfg(any(not(feature = "maud-0-28"), feature = "maud-0-27"))]
    #[test]
    fn templates_pass_individual_attributes_to_borrowed_components() {
        use button as app_button;

        let output = html! {
            app-button label="Save" payload=(Payload(String::from(": ")));
            lazy-button label="Save" payload=(Payload(String::from("draft")));
        };
        assert_eq!(output.into_string(), "Save: draft");
    }
}
