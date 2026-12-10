//! The only source mentioning these two independent library entries is this fragment.
#[allow(clippy::enum_variant_names, reason = "generated Tag variants share their manifest prefix")]
mod bindings {
    include!(concat!(env!("OUT_DIR"), "/bundle.rs"));
}
mod ui {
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
    let _decoy = r#"ui::html! { x-unused id="decoy" {} }"#;
    macro_rules! identity {
        ($expr:expr) => {
            $expr
        };
    }
    let _ = stringify!(ui::html! { x-unused {} });
    let mut parts = vec![ui::html! { x-card aria-label="Save" {} }];
    let rows = [Some(maud::html! { "Notice: " }), None]
        .into_iter()
        .map(|row| match row {
            Some(prefix) => identity!(ui::html! { (prefix) (b::html! { acme-notice {} }) }),
            None => maud::html! {},
        })
        .collect::<Vec<_>>();
    parts.extend(rows);
    maud::html! { section { @for part in parts { (part) } } }
}

#[test]
fn mixed_kit_fragment_selects_both_registrations() {
    // Do not seed the source scanner with quoted tag names or expected HTML.
    let card = ["x", "card"].join("-");
    let notice = ["acme", "notice"].join("-");
    assert_eq!(
        fragment().0,
        format!(
            r#"<section><{card} aria-label="Save"></{card}>Notice: <{notice}></{notice}></section>"#
        )
    );
    let js = std::str::from_utf8(bindings::BUNDLE_BYTES).unwrap();
    for tag in [card, notice, ["x", "button"].join("-"), ["x", "spinner"].join("-")] {
        assert!(js.contains(&tag), "missing registration for {tag}");
    }
    assert_eq!(js.matches("customElements.define(").count(), 4);
    assert!(!js.contains(&["x", "unused"].join("-")));
}
