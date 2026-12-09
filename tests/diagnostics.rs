#[cfg(test)]
mod tests {
    use quote::ToTokens;
    use rstest::rstest;
    use sofi::{Diagnostic, Member, Unsupported, html::Elements};

    /// The names of the public structs and enums in `code`, in order.
    fn public_types(code: &str) -> Vec<String> {
        syn::parse_file(code).unwrap().items.iter().filter_map(type_name).collect()
    }

    fn type_name(item: &syn::Item) -> Option<String> {
        syn::parse2::<syn::ItemStruct>(item.to_token_stream())
            .ok()
            .filter(|parsed| matches!(parsed.vis, syn::Visibility::Public(_)))
            .map(|parsed| parsed.ident.to_string())
            .or_else(|| enum_name(item))
    }

    fn enum_name(item: &syn::Item) -> Option<String> {
        syn::parse2::<syn::ItemEnum>(item.to_token_stream())
            .ok()
            .filter(|parsed| matches!(parsed.vis, syn::Visibility::Public(_)))
            .map(|parsed| parsed.ident.to_string())
    }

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
    #[case::unresolved_lists_no_property_html_ignores(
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

    #[cfg(feature = "leptos")]
    #[rstest]
    #[case::unknown_default("x-default", vec![])]
    #[case::unsupported_union("x-mixed", vec![(Member::Attribute, "input"), (Member::Property, "current")])]
    fn generic_default_diagnostics(#[case] tag: &str, #[case] warnings: Vec<(Member, &str)>) {
        let generated =
            sofi::leptos::Elements::new("fixtures/generic-default/custom-elements.json")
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

    #[cfg(feature = "leptos")]
    fn settable() -> Diagnostic {
        Diagnostic::Unresolved {
            tag: "x-a".parse().unwrap(),
            member: Member::Property,
            name: "settable".to_owned(),
            ty: "Settable".to_owned(),
        }
    }

    #[cfg(feature = "leptos")]
    #[test]
    fn unresolved_lists_the_writable_property_a_client_backend_reads() {
        let generated = sofi::leptos::Elements::new("fixtures/unresolved.json").generate().unwrap();
        assert_eq!(generated.diagnostics().collect::<Vec<_>>(), [&mystery(), &settable()]);
    }

    #[cfg(feature = "leptos")]
    #[test]
    fn one_manifest_in_several_placements_warns_once() {
        let manifest = "fixtures/unresolved.json";
        let plan = sofi::Codegen::from([
            sofi::Codegen::file("a.rs", sofi::leptos::Elements::new(manifest)),
            sofi::Codegen::file("b.rs", sofi::leptos::Elements::new(manifest)),
        ]);
        assert_eq!(
            plan.output().unwrap().diagnostics,
            [(manifest.into(), mystery()), (manifest.into(), settable())]
        );
    }

    #[test]
    fn messages_name_the_backend_as_they_did_before_the_trait() {
        let maud = Diagnostic::Unsupported {
            backend: "maud",
            tag: "x-0b2".parse().unwrap(),
            what: Unsupported::Tag,
        };
        assert_eq!(maud.to_string(), "<x-0b2> is not a valid Maud tag, no component markup");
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
        // The public output is Rust source; the skipped tag has no type.
        assert_eq!(public_types(&generated.to_string()), ["Html", "FontFaceChart", "Tag"]);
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
        // The public output is Rust source; the bad names have no setter.
        assert_eq!(methods(&generated.to_string(), "XA"), ["new", "ok", "fine", "fine_markup"]);
    }
}
