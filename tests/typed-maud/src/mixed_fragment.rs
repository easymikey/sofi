//! The only source mentioning these two independent library entries is this fragment.
#[allow(clippy::enum_variant_names, reason = "generated Tag variants share their manifest prefix")]
mod bindings {
    include!(concat!(env!("OUT_DIR"), "/bundle.rs"));
}
mod a {
    kitgen::bind_maud!(crate::mixed_fragment::bindings::lib_acme_kit);
}
mod b {
    kitgen::bind_maud!(crate::mixed_fragment::bindings::lib_notice_kit);
}

fn fragment() -> maud::Markup {
    macro_rules! not_html {
        ($($t:tt)*) => {};
    }
    not_html! { x-unused {} }
    let _decoy = r#"a::html! { x-unused id="decoy" {} }"#;
    a::html! { section { x-card aria-label = "Save" {} (b::html ! { acme-notice {} }) } }
}

#[test]
fn mixed_kit_fragment_selects_both_registrations() {
    // Do not seed the source scanner with quoted tag names or expected HTML.
    let card = ["x", "card"].join("-");
    let notice = ["acme", "notice"].join("-");
    assert_eq!(
        fragment().0,
        format!(r#"<section><{card} aria-label="Save"></{card}><{notice}></{notice}></section>"#)
    );
    let js = std::str::from_utf8(bindings::BUNDLE_BYTES).unwrap();
    for tag in [card, notice, ["x", "button"].join("-"), ["x", "spinner"].join("-")] {
        assert!(js.contains(&tag), "missing registration for {tag}");
    }
    assert!(!js.contains(&["x", "unused"].join("-")));
}
