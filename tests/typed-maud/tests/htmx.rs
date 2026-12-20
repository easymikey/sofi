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

#[cfg(feature = "experimental-htmx")]
#[test]
fn dynamic_swaps_require_validation() -> Result<(), kitgen::InvalidHxSwap> {
    use kitgen::{HxSwap, InvalidHxSwap};
    let outer: HxSwap = kitgen::hx_swap!("outerHTML show:none");
    let swap = HxSwap::try_from(String::from("innerHTML show:none"))?;
    let _markup = kitgen::maud_html!(ui;
        ui-button hx-swap=(swap);
        ui-button hx-swap=[Some(outer)];
        ui-button hx-swap=("outerHTML");
    );
    ["", "innerHtml", "swap:", "none outerHTML", "outerHTML wrong:1s"].into_iter().for_each(
        |invalid| {
            assert_eq!(invalid.parse::<HxSwap>(), Err(InvalidHxSwap));
            assert_eq!(HxSwap::from_static(invalid), Err(InvalidHxSwap));
        },
    );
    Ok(())
}

#[cfg(all(feature = "experimental-htmx", feature = "experimental-components"))]
#[test]
fn kit_accepts_validated_swaps() -> Result<(), kitgen::InvalidHxSwap> {
    mod kit {
        use kitgen::components::Attrs;
        #[kitgen::component]
        pub fn notice(attrs: Attrs) -> maud::Markup {
            attrs.apply(maud::html! { i {} })
        }
    }
    let _markup = kitgen::maud_html!(ui;
        kit-notice hx-swap=("delete".parse()?);
        kit-notice hx-swap=[None];
    );
    Ok(())
}
