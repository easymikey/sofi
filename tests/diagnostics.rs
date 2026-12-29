fn public_struct_name(item: &syn::Item) -> Option<String> {
    let syn::Item::Struct(item) = item else { return None };
    matches!(item.vis, syn::Visibility::Public(_)).then(|| item.ident.to_string())
}

#[cfg(test)]
mod tests {
    use quote::ToTokens;
    use rstest::rstest;
    use sofi::{Diagnostic, Member, maud::Elements};

    /// The names of the `pub fn`s in the inherent `impl` blocks of `ty` in `code`.
    fn methods(code: &str, ty: &str) -> Vec<String> {
        syn::parse_file(code)
            .unwrap()
            .items
            .iter()
            .filter_map(|item| inherent_impl(item, ty))
            .flat_map(|item| item.items.iter().filter_map(method_name).collect::<Vec<_>>())
            .collect()
    }

    fn inherent_impl(item: &syn::Item, ty: &str) -> Option<syn::ItemImpl> {
        syn::parse2::<syn::ItemImpl>(item.to_token_stream()).ok().filter(|item| is_for(item, ty))
    }

    fn is_for(item: &syn::ItemImpl, ty: &str) -> bool {
        item.trait_.is_none()
            && syn::parse2::<syn::Path>(item.self_ty.to_token_stream())
                .is_ok_and(|path| path.is_ident(ty))
    }

    fn method_name(item: &syn::ImplItem) -> Option<String> {
        syn::parse2::<syn::ImplItemFn>(item.to_token_stream())
            .ok()
            .filter(|item| matches!(item.vis, syn::Visibility::Public(_)))
            .map(|item| item.sig.ident.to_string())
    }

    #[rstest]
    #[case::duplicate_tag_and_unresolved(
        "fixtures/diagnostics.json",
        vec![
            Diagnostic::DuplicateTag { tag: "x-a".parse().unwrap(), module: "x.js".to_owned() },
            mystery(),
        ]
    )]
    #[case::maud_reports_unresolved_attributes_but_not_property_only_types(
        "fixtures/unresolved.json",
        vec![mystery()]
    )]
    fn diagnostics_of(#[case] fixture: &str, #[case] expected: Vec<Diagnostic>) {
        let generated = Elements::new(fixture).generate().unwrap();
        assert_eq!(
            generated.diagnostics().collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>()
        );
    }

    #[rstest]
    #[case::unknown_default("x-default", vec![])]
    #[case::unsupported_union("x-mixed", vec![(Member::Attribute, "input")])]
    fn generic_default_diagnostics(#[case] tag: &str, #[case] warnings: Vec<(Member, &str)>) {
        let generated = Elements::new("fixtures/generic-default/custom-elements.json")
            .only([tag.parse().unwrap()])
            .generate()
            .unwrap();
        let expected = warnings.into_iter().map(|(member, name)| Diagnostic::Unresolved {
            tag: tag.parse().unwrap(),
            member,
            name: name.to_owned(),
            ty: "string | symbol".to_owned(),
        });
        assert_eq!(
            generated.diagnostics().cloned().collect::<Vec<_>>(),
            expected.collect::<Vec<_>>()
        );
    }

    fn mystery() -> Diagnostic {
        Diagnostic::Unresolved {
            tag: "x-a".parse().unwrap(),
            member: Member::Attribute,
            name: "mystery".to_owned(),
            ty: "Mystery".to_owned(),
        }
    }

    #[test]
    fn one_manifest_in_several_placements_warns_once() {
        let manifest = "fixtures/unresolved.json";
        let plan = sofi::Codegen::from([
            sofi::Codegen::file("a.rs", Elements::new(manifest)),
            sofi::Codegen::file("b.rs", Elements::new(manifest)),
        ]);
        assert_eq!(plan.output().unwrap().diagnostics, [(manifest.into(), mystery())]);
    }

    #[test]
    fn a_tag_that_is_no_custom_element_name_is_reported_and_skipped() {
        let generated = Elements::new("fixtures/invalid-tag.json").generate().unwrap();
        let diagnostics: Vec<&Diagnostic> = generated.diagnostics().collect();
        assert_eq!(
            diagnostics,
            [
                &Diagnostic::InvalidTag { tag: "Plain".to_owned(), module: "x.js".to_owned() },
                &Diagnostic::InvalidTag { tag: "font-face".to_owned(), module: "x.js".to_owned() },
            ]
        );
        assert_eq!(diagnostics[0].diagnostic_code(), "SOFI0603");
        assert_eq!(
            diagnostics[0].to_string(),
            r#"tag "Plain" in "x.js" is not a custom element name, skipping it"#
        );
        // The public output is Rust source; the skipped tag has no type.
        let file = syn::parse_file(&generated.to_string()).unwrap();
        let structs: Vec<_> =
            file.items.iter().filter_map(crate::diagnostics::public_struct_name).collect();
        assert_eq!(structs, ["FontFaceChart"]);
    }

    #[test]
    fn a_package_json_that_is_not_json_is_a_diagnostic() {
        let generated =
            Elements::new("fixtures/broken-package/custom-elements.json").generate().unwrap();
        let diagnostics: Vec<&Diagnostic> = generated.diagnostics().collect();
        assert!(
            matches!(diagnostics.as_slice(), [Diagnostic::InvalidPackageJson { .. }]),
            "{diagnostics:?}"
        );
        // Displays as `<path>: <problem>`; the problem is not empty.
        let messages: Vec<String> = diagnostics.iter().map(ToString::to_string).collect();
        assert!(
            messages.first().is_some_and(
                |text| text.contains("broken-package/package.json: ") && !text.ends_with(": ")
            ),
            "{messages:?}"
        );
    }

    #[test]
    fn attribute_and_slot_names_that_can_break_markup_are_reported_and_skipped() {
        let generated = Elements::new("fixtures/invalid-names.json").generate().unwrap();
        let diagnostics: Vec<&Diagnostic> = generated.diagnostics().collect();
        assert_eq!(
            diagnostics,
            [
                &Diagnostic::InvalidName {
                    tag: "x-a".parse().unwrap(),
                    name: "a onfocus=alert(1) b".to_owned(),
                },
                &Diagnostic::InvalidName {
                    tag: "x-a".parse().unwrap(),
                    name: "s\" onmouseover=\"alert(1)".to_owned(),
                },
            ]
        );
        assert_eq!(diagnostics[0].diagnostic_code(), "SOFI0604");
        assert_eq!(
            diagnostics[0].to_string(),
            r#"<x-a> name "a onfocus=alert(1) b" is not a markup name, skipping it"#
        );
        // The public output is Rust source; the bad names have no setter.
        assert_eq!(methods(&generated.to_string(), "XA"), ["new", "ok", "fine", "fine_markup"]);
    }
}
