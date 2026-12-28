use sofi_typed_maud_tests::bindings::lib_acme_kit as ui;

mod kit {
    #[kitgen::component]
    pub fn notice(attrs: kitgen::components::Attrs) -> maud::Markup {
        attrs.apply(maud::html! { i {} })
    }
}

fn main() {
    let _ = kitgen::maud_html!(htmx; ui; div data-other="x" {});
    let _ = kitgen::maud_html!(htmx; ui; x-card data-di=[Some("a")];);
    let _ = kitgen::maud_html!(htmx; ui; kit-notice data-unlisted[true];);
}
