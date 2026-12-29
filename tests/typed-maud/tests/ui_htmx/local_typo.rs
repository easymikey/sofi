mod kit {
    use maud::Markup;
    use kitgen::components::Attrs;
    #[kitgen::component]
    pub fn notice(icon: &str, attrs: Attrs) -> Markup {
        kitgen::html! { i attrs=(attrs) { (icon) } }
    }
}

fn main() {
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; kit-notice icon="x" hx-psot="/x";);
}
