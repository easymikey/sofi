mod kit {
    use maud::{Markup, html};
    use kitgen::components::Attrs;
    #[kitgen::component]
    pub fn notice(icon: &str, attrs: Attrs) -> Markup {
        attrs.apply(html! { i { (icon) } })
    }
}

fn main() {
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; kit-notice icon="x" hx-psot="/x";);
}
