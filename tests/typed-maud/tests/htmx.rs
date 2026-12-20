//! `hx-*` attributes on plain tags, with and without `experimental-htmx`.
use sofi_typed_maud_tests::ui;

#[cfg(feature = "experimental-htmx")]
#[test]
fn known_attributes_and_swap_values_render() {
    let rendered = kitgen::maud_html!(ui;
        ui-button hx-post=("/x") hx-target="#out" hx-swap="outerHTML swap:1s settle:100ms"
            hx-on::after-request="done()" hx-boost;
    );
    assert_eq!(
        rendered.into_string(),
        r##"<ui-button hx-post="/x" hx-target="#out" hx-swap="outerHTML swap:1s settle:100ms" hx-on::after-request="done()" hx-boost></ui-button>"##
    );
}

#[cfg(feature = "experimental-htmx")]
#[test]
fn swap_with_only_modifiers_is_valid() {
    let rendered = kitgen::maud_html!(ui; ui-button hx-swap="swap:1s";);
    assert_eq!(rendered.into_string(), r#"<ui-button hx-swap="swap:1s"></ui-button>"#);
}

#[cfg(not(feature = "experimental-htmx"))]
#[test]
fn hx_typos_pass_through_without_the_feature() {
    let rendered = kitgen::maud_html!(ui; ui-button hx-targt="#x" hx-swap="whatever";);
    assert_eq!(
        rendered.into_string(),
        r##"<ui-button hx-targt="#x" hx-swap="whatever"></ui-button>"##
    );
}
