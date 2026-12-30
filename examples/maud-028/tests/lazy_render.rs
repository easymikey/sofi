//! Nested local and generated components share Maud 0.28's enclosing output.
sofi::slay!();

#[cfg(test)]
mod tests {
    use std::cell::{Cell, OnceCell};

    use crate::slay::{Html, ToHtml, component, html, html_lazy, render_fn};

    #[component]
    fn action_label(content: &dyn ToHtml) -> impl ToHtml + '_ {
        html_lazy! { span { (content) } }
    }

    #[component]
    fn save_action(label: &dyn ToHtml) -> impl ToHtml + '_ {
        html_lazy! { x-button variant="primary" { action-label content=(label); } }
    }

    #[test]
    fn repeated_actions_write_directly_to_the_page() {
        let destination = OnceCell::new();
        let writes = Cell::new(0);
        let probe = render_fn(|output| {
            let address = std::ptr::from_mut(output).addr();
            assert_eq!(*destination.get_or_init(|| address), address);
            writes.set(writes.get() + 1);
        });
        let label = &probe;
        let action = html_lazy! { save-action label=(label); };
        assert_eq!(writes.get(), 0);

        let _: Html = html! { (probe) (action) (action) };
        assert_eq!(writes.get(), 3);
    }
}
