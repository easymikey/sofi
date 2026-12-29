mod kit {
    use kitgen::components::Attrs;

    #[kitgen::component]
    pub fn notice(attrs: Attrs) -> maud::Markup {
        kitgen::html! { i attrs=(attrs) {} }
    }
}

fn main() {
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; form hx-boost="yes" {});
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; ui-button hx-target=("closest"););
    let _ =
        kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; kit-notice hx-trigger="click delay:soon";);
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; form hx-sync=("this:unknown") {});
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; ui-button hx-swap="swap:soon";);
}
