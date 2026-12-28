use sofi::{Cache, html::Elements};

/// The generated source of the manifest `fixtures/<manifest>.json` with
/// the type package `fixtures/<types>`, else the error text.
fn generated(manifest: &str, types: Option<&str>) -> String {
    types
        .into_iter()
        .fold(
            Elements::new(format!("fixtures/{manifest}.json")).cache(Cache::new("fixtures/cache")),
            |elements, package| elements.types(format!("fixtures/{package}")),
        )
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use quote::ToTokens as _;
    use rstest::rstest;
    use sofi_compile_tests::for_html::names::{self, Level, Size, Size2, XA, XAB, XAMode, XD};

    use crate::names::generated;

    #[test]
    fn collisions_with_traits_and_serde_keep_user_names() {
        use sofi_compile_tests::for_html::colliding_traits::{Sized, SizedStyle, Visitor};

        let status: Visitor = serde_json::from_str(r#""err""#).unwrap();
        assert_eq!(status, Visitor::Err);
        assert_eq!("ok".parse::<Visitor>().unwrap(), Visitor::Ok);
        assert_eq!(Sized::new().status(status), Sized::new().attr("status", "err"));
        assert_ne!(SizedStyle::new().default("blue"), SizedStyle::new());
    }

    #[test]
    fn generated_code_snapshot() {
        insta::assert_snapshot!("names", generated("names", Some("names")));
    }

    fn renamed_fields_html() -> String {
        XA::new()
            .r#type("t")
            .self_("s")
            .foo_bar_2(2.0)
            .children_2("c")
            .children(names::Html::Raw("<b></b>".to_owned()))
            .mode(XAMode::Empty)
            .level(Level::High)
            .to_string()
    }

    #[rstest]
    #[case(" type=\"t\"")]
    #[case(" self=\"s\"")]
    #[case(" foo-bar=\"2\"")]
    #[case(" children=\"c\"")]
    #[case(" mode=\"\"")]
    #[case(" level=\"2\"")]
    #[case("><b></b></x-a>")]
    fn renders_renamed_fields_under_original_names(#[case] part: &str) {
        let html = renamed_fields_html();
        assert!(html.contains(part), "{part} missing in {html}");
    }

    #[test]
    fn cyrillic_and_cjk_attribute_names_become_ascii_fields() {
        let element = XA::new().iolka("c").zhong("z");

        let html = element.to_string();

        assert!(html.contains(" Ёлка=\"c\""), "{html}");
        assert!(html.contains(" 中=\"z\""), "{html}");
    }

    #[rstest]
    #[case(1e21, "1e+21")]
    #[case(1e-7, "1e-7")]
    #[case(1.5e300, "1.5e+300")]
    #[case(-2.5e-10, "-2.5e-10")]
    #[case(-0.0, "0")]
    #[case(0.0, "0")]
    #[case(1e20, "100000000000000000000")]
    #[case(0.000_001, "0.000001")]
    #[case(f64::NAN, "NaN")]
    #[case(f64::NEG_INFINITY, "-Infinity")]
    fn numeric_attributes_print_like_js_string(#[case] number: f64, #[case] text: &str) {
        let element = XA::new().foo_bar_2(number);

        let html = element.to_string();

        assert!(html.contains(&format!(" foo-bar=\"{text}\"")), "{html}");
    }

    #[test]
    fn renders_enum_variants_under_original_values() {
        assert_eq!(XAMode::Empty2.as_str(), " ");
        assert_eq!(XAMode::V1_2.as_str(), "1.2");
    }

    #[test]
    fn same_alias_name_with_different_definitions_stays_apart() {
        assert!(XAB::new().size(Size2::Tiny).to_string().contains(" size=\"tiny\""));
        assert!(XD::new().size(Size::Small).to_string().contains(" size=\"small\""));
    }

    /// Names of the structs and enums at the top level of `source`.
    fn type_names(source: &str) -> syn::Result<Vec<String>> {
        Ok(syn::parse_file(source)?.items.iter().filter_map(type_name).collect())
    }

    fn type_name(item: &syn::Item) -> Option<String> {
        let tokens = item.to_token_stream();
        syn::parse2::<syn::ItemStruct>(tokens.clone())
            .map(|parsed| parsed.ident)
            .or_else(|_| syn::parse2::<syn::ItemEnum>(tokens).map(|parsed| parsed.ident))
            .ok()
            .map(|ident| ident.to_string())
    }

    #[rstest]
    #[case("button", None)]
    #[case("json", None)]
    #[case("names", Some("names"))]
    #[case("lion-0.26.0", Some("lion/dist-types"))]
    #[case("material-web-2.5.0", None)]
    #[case("shoelace-2.20.1", None)]
    #[case("webawesome-3.14.0", Some("webawesome"))]
    fn every_fixture_has_unique_type_names(#[case] manifest: &str, #[case] types: Option<&str>) {
        let names = type_names(&generated(manifest, types)).unwrap();
        let unique: BTreeSet<&String> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "repeated type names in {names:?}");
    }
}
