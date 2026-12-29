//! Check project names through the schema emitted by `sync`.
#![cfg(feature = "used-bundle")]

#[cfg(test)]
mod tests {
    use sofi_typed_maud_tests::bindings::lib_acme_kit as ui;

    mod kit {
        #[kitgen::component]
        pub fn notice(attrs: kitgen::components::Attrs) -> maud::Markup {
            kitgen::html! { i attrs=(attrs) {} }
        }
    }

    use kit::notice as kit_notice;

    #[test]
    fn configured_names_compile() {
        let _ = kitgen::maud_html!(ui; div data-id="a" {});
        let _ = kitgen::maud_html!(ui; x-card data-id=[Some("a")] data-confirm[true];);
        let _ = kitgen::maud_html!(ui; kit-notice data-confirm="yes";);
    }

    #[test]
    fn ordinary_templates_ignore_configured_names() {
        let _ = kitgen::maud_html!(ui; x-card data-other="ok";);
        let _ = kitgen::maud_html!(ui; kit-notice data-other="ok";);
    }

    #[cfg(feature = "htmx")]
    #[test]
    fn unlisted_names_fail_on_native_typed_and_local_tags() {
        let _ = kitgen::maud_html!(htmx; ui;
            div data-id="a" {}
            x-card data-id=[Some("a")] data-confirm[true];
            kit-notice data-confirm="yes";
        );
        trybuild::TestCases::new().compile_fail("tests/ui_data/*.rs");
    }
}
