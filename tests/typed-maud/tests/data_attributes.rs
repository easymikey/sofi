//! Check project names through the schema emitted by `sync_used_bundle`.
#![cfg(feature = "used-bundle")]

#[cfg(test)]
mod tests {
    use sofi_typed_maud_tests::bindings::lib_acme_kit as ui;

    #[cfg(feature = "experimental-components")]
    mod kit {
        #[kitgen::component]
        pub fn notice(attrs: kitgen::components::Attrs) -> maud::Markup {
            attrs.apply(maud::html! { i {} })
        }
    }

    #[test]
    fn configured_names_compile() {
        let _ = kitgen::maud_html!(ui; div data-id="a" {});
        let _ = kitgen::maud_html!(ui; x-card data-id=[Some("a")] data-confirm[true];);
        #[cfg(feature = "experimental-components")]
        let _ = kitgen::maud_html!(ui; kit-notice data-confirm="yes";);
    }

    #[cfg(not(feature = "experimental-htmx"))]
    #[test]
    fn feature_off_ignores_configured_names() {
        let _ = kitgen::maud_html!(ui; x-card data-other="ok";);
        #[cfg(feature = "experimental-components")]
        let _ = kitgen::maud_html!(ui; kit-notice data-other="ok";);
    }

    #[cfg(all(feature = "experimental-htmx", feature = "experimental-components"))]
    #[test]
    fn unlisted_names_fail_on_native_typed_and_local_tags() {
        trybuild::TestCases::new().compile_fail("tests/ui_data/*.rs");
    }
}
