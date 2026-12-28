mod kit {
    use kitgen::components::Attrs;
    #[kitgen::component]
    pub fn notice(attrs: Attrs) -> maud::Markup {
        attrs.apply(maud::html! { i {} })
    }
}

fn main() {
    let swap = String::from("innerHtml");
    let optional = Some("innerHtml");
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; ui-button hx-swap=(swap););
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; kit-notice hx-swap=[optional];);
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; kit-notice hx-swap=("innerHtml"););
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; ui-button hx-swap;);
}
