use sofi::{Cache, maud::Elements};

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
    use rstest::rstest;
    use sofi_compile_tests::for_maud::names::{Level, Size, Size2, XA, XAB, XAMode, XD};
    use sofi_test_common::fixture;

    use crate::names::generated;

    #[test]
    fn prelude_names_and_default_setter_do_not_shadow_traits() {
        use sofi_compile_tests::for_maud::colliding_traits::{UiSized, UiSizedStyle, Visitor};

        let status: Visitor = "err".parse().unwrap();
        assert_eq!(status, Visitor::Err);
        assert_eq!("ok".parse::<Visitor>().unwrap(), Visitor::Ok);
        assert_eq!(UiSized::new().status(status), UiSized::new().attr("status", "err"));
        assert_ne!(UiSizedStyle::new().default("blue"), UiSizedStyle::new());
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
            .children(maud::PreEscaped("<b></b>"))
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

    // The full-kit consumer pins Lion's dependencies, which changes the generated types.
    #[test]
    fn lion_without_pins_compiles() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("lion.rs");
        fixture::write(&source, generated("lion-0.26.0", Some("lion/dist-types"))).unwrap();
        let compiled = crate::support::with_maud(fixture::rustc())
            .args(["--crate-type=lib", "--emit=metadata", "--out-dir"])
            .arg(dir.path())
            .arg(source)
            .output()
            .unwrap();
        assert!(compiled.status.success(), "{}", String::from_utf8(compiled.stderr).unwrap());
    }
}
