mod kit {
    use kitgen::components::Attrs;
    #[kitgen::component]
    pub fn notice(attrs: Attrs) -> maud::Markup {
        kitgen::html! { i attrs=(attrs) {} }
    }
}

fn main() { use kit::notice as kit_notice;
    let swap = String::from("innerHtml");
    let optional = Some("innerHtml");
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; ui-button hx-swap=(swap););
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; kit-notice hx-swap=[optional];);
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; kit-notice hx-swap=("innerHtml"););
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; ui-button hx-swap;);
}
