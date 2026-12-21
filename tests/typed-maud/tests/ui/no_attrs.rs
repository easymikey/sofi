mod kit {
    use maud::{Markup, html};
    #[kitgen::component]
    pub fn notice(icon: &str) -> Markup {
        html! { i { (icon) } }
    }
}

fn main() {
    let _ = kitgen::maud_html!(sofi_typed_maud_tests::ui; kit-notice icon="x" hx-post="/x";);
}
