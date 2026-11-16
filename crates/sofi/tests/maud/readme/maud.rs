use sofi_compile_tests::for_maud::shoelace;

use shoelace::{SlButton, SlButtonVariant};

fn ready() -> maud::Markup {
    maud::html! {
        p { "Ready?" }
        (SlButton::new().variant(SlButtonVariant::Danger).children(maud::html! { "Go" }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_the_markup() {
        let html = ready().into_string();
        assert_eq!(
            html,
            r#"<p>Ready?</p><sl-button variant="danger">Go</sl-button>"#
        );
    }
}
