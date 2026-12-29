mod kit {
    use maud::{Markup, html};
    #[kitgen::component]
    pub fn notice(icon: &str, children: Markup) -> Markup {
        html! { i { (icon) (children) } }
    }
}

fn main() { use kit::notice as kit_notice;
    let _ = kitgen::maud_html!(sofi_typed_maud_tests::ui; kit-notice { "x" });
}
