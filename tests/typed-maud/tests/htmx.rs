//! `hx-*` attributes on plain tags, with and without `htmx`.
#[cfg(feature = "htmx")]
use kitgen::HxSwap;
use sofi_typed_maud_tests::ui;

#[cfg(feature = "htmx")]
#[test]
fn known_attributes_and_swap_values_render() {
    let rendered = kitgen::maud_html!(htmx; ui;
        ui-button hx-post=("/x") hx-target="#out" hx-swap="outerHTML swap:1s settle:100ms"
            hx-on::after-request="done()" hx-boost;
    );
    assert_eq!(
        rendered.into_string(),
        r##"<ui-button hx-post="/x" hx-target="#out" hx-swap="outerHTML swap:1s settle:100ms" hx-on::after-request="done()" hx-boost></ui-button>"##
    );
}

#[cfg(feature = "htmx")]
#[test]
fn swap_with_only_modifiers_is_valid() {
    let rendered = kitgen::maud_html!(htmx; ui; ui-button hx-swap="swap:1s";);
    assert_eq!(rendered.into_string(), r#"<ui-button hx-swap="swap:1s"></ui-button>"#);
}

#[test]
fn hx_typos_pass_through_without_opt_in() {
    let _: maud::Markup = kitgen::local_html!(div xh-get="/" hx-targt="#x" {});
    mod plain {
        kitgen::bind_maud!(sofi_typed_maud_tests::ui);
    }
    let _: maud::Markup = plain::html! { ui-button hx-swap=(String::from("whatever")); };
    let rendered = kitgen::maud_html!(ui; ui-button hx-targt="#x" hx-swap="whatever";);
    assert_eq!(
        rendered.into_string(),
        r##"<ui-button hx-targt="#x" hx-swap="whatever"></ui-button>"##
    );
}

#[cfg(feature = "htmx")]
#[test]
fn dynamic_swaps_require_validation() -> Result<(), kitgen::InvalidHxSwap> {
    let _: maud::Markup = kitgen::local_html! { htmx; div hx-swap=("delete".parse()?) {} };
    let outer: HxSwap = kitgen::hx_swap!("outerHTML show:none");
    let swap = HxSwap::try_from(String::from("innerHTML show:none"))?;
    let _markup = kitgen::maud_html!(htmx; ui;
        ui-button hx-swap=(swap);
        ui-button hx-swap=[Some(outer)];
        ui-button hx-swap=("outerHTML");
    );
    Ok(())
}

#[cfg(feature = "htmx")]
mod kit {
    use kitgen::components::Attrs;

    #[kitgen::component]
    pub fn notice(attrs: Attrs) -> maud::Markup {
        attrs.apply(maud::html! { i {} })
    }
}

#[cfg(feature = "htmx")]
#[test]
fn kit_accepts_validated_swaps() -> Result<(), kitgen::InvalidHxSwap> {
    let _markup = kitgen::maud_html!(htmx; ui;
        kit-notice hx-swap=("delete".parse()?);
        kit-notice hx-swap=[None];
    );
    Ok(())
}

#[cfg(feature = "htmx")]
#[test]
fn checked_literals_and_dynamic_attributes_compile() {
    fn search_trigger() -> String {
        String::from("input changed delay:250ms")
    }

    let target = "#out";
    let _markup = kitgen::maud_html!(htmx; ui;
        form hx-boost="true" hx-target=("closest form") hx-trigger="submit once" hx-sync="this:drop" {}
        div hx-trigger=[Some(search_trigger())] hx-target=[Some(target)]
            hx-swap=[Some(kitgen::hx_swap!("outerHTML show:none"))] {}
        ui-button hx-boost=("false") hx-target=(target) hx-sync=[Some("this:replace")]
            hx-trigger=(search_trigger());
        kit-notice hx-trigger=("input changed delay:250ms") hx-sync=("closest form:queue last")
            hx-target=[Some(target)] hx-boost=("TRUE".to_lowercase());
    );
}
