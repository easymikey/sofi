//! Positional components can borrow the attributes collected by their builders.

#[cfg(test)]
mod tests {
    use kitgen::prelude::{Attrs, Html, ToHtml, component, html, html_lazy};

    #[component]
    fn app_dialog(attrs: &Attrs) -> Html {
        let expected = Attrs::new()
            .with("role", Some("dialog".into()))
            .with("aria-label", Some("Save".into()));
        assert_eq!(attrs, &expected);
        html! { dialog attrs=(attrs) {} }
    }

    #[test]
    fn forwards_global_and_named_attributes_by_reference() {
        let _: Html = html! { app-dialog role="dialog" aria-label="Save"; };
    }

    #[component]
    fn lazy_panel<'a>(label: &'a str, attrs: &'a Attrs) -> impl ToHtml + 'a {
        html_lazy! {
            @if attrs == &Attrs::new() { (label) }
        }
    }

    #[test]
    fn lazy_output_can_borrow_the_empty_default() {
        let label = String::from("Empty");
        let result = html! { lazy-panel label=(&label); };
        assert_eq!(result.into_string(), label);
    }
}
