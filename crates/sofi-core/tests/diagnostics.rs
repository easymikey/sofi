//! Problems that do not stop generation come back as data.

#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]

use quote::ToTokens;
use sofi_core::{Diagnostic, backend::Unsupported, html::Elements};

type Test = Result<(), Box<dyn std::error::Error>>;

/// The names of the public structs and enums in `code`, in order.
fn public_types(code: &str) -> Result<Vec<String>, syn::Error> {
    Ok(syn::parse_file(code)?
        .items
        .iter()
        .filter_map(type_name)
        .collect())
}

fn type_name(item: &syn::Item) -> Option<String> {
    let tokens = item.to_token_stream();
    syn::parse2::<syn::ItemStruct>(tokens.clone())
        .map(|parsed| parsed.ident)
        .or_else(|_| syn::parse2::<syn::ItemEnum>(tokens).map(|parsed| parsed.ident))
        .ok()
        .map(|ident| ident.to_string())
}

/// The names of the `pub fn`s in the inherent `impl` blocks of `ty` in `code`.
fn methods(code: &str, ty: &str) -> Result<Vec<String>, syn::Error> {
    Ok(syn::parse_file(code)?
        .items
        .iter()
        .filter_map(|item| inherent_impl(item, ty))
        .flat_map(|item| {
            item.items
                .iter()
                .filter_map(method_name)
                .collect::<Vec<_>>()
        })
        .collect())
}

fn inherent_impl(item: &syn::Item, ty: &str) -> Option<syn::ItemImpl> {
    syn::parse2::<syn::ItemImpl>(item.to_token_stream())
        .ok()
        .filter(|item| {
            item.trait_.is_none()
                && syn::parse2::<syn::Path>(item.self_ty.to_token_stream())
                    .is_ok_and(|path| path.is_ident(ty))
        })
}

fn method_name(item: &syn::ImplItem) -> Option<String> {
    syn::parse2::<syn::ImplItemFn>(item.to_token_stream())
        .ok()
        .map(|item| item.sig.ident.to_string())
}

#[test]
fn duplicate_tag_and_unresolved_for_every_backend() -> Test {
    let generated = Elements::new("tests/fixtures/diagnostics.json").generate()?;
    let found: Vec<&Diagnostic> = generated.diagnostics().collect();
    assert_eq!(
        found,
        [
            &Diagnostic::DuplicateTag {
                tag: "x-a".parse()?,
                module: "x.js".to_owned(),
            },
            &Diagnostic::Unresolved {
                tag: "x-a".parse()?,
                names: vec!["mystery".to_owned()],
            },
        ]
    );
    Ok(())
}

#[test]
fn messages_name_the_backend_as_they_did_before_the_trait() -> Test {
    let maud = Diagnostic::Unsupported {
        backend: "maud",
        tag: "x-0b2".parse()?,
        what: Unsupported::Tag,
    };
    assert_eq!(
        maud.to_string(),
        "<x-0b2> is not a valid Maud tag, no component markup"
    );
    Ok(())
}

#[test]
fn a_tag_that_is_no_custom_element_name_is_reported_and_skipped() -> Test {
    let generated = Elements::new("tests/fixtures/invalid-tag.json").generate()?;
    let found: Vec<&Diagnostic> = generated.diagnostics().collect();
    assert_eq!(
        found,
        [&Diagnostic::InvalidTag {
            tag: "Plain".to_owned(),
            module: "x.js".to_owned(),
        }]
    );
    // The public output is Rust source; the skipped tag has no type.
    assert_eq!(public_types(&generated.to_string())?, ["Html", "XA", "Tag"]);
    Ok(())
}

#[test]
fn a_package_json_that_is_not_json_is_a_diagnostic() -> Test {
    let generated = Elements::new("tests/fixtures/broken-package/custom-elements.json")
        .generate()?;
    let found: Vec<&Diagnostic> = generated.diagnostics().collect();
    assert!(
        matches!(found.as_slice(), [Diagnostic::InvalidPackageJson { .. }]),
        "{found:?}"
    );
    // Displays as `<path>: <problem>`; the problem is not empty.
    let shown: Vec<String> = found.iter().map(ToString::to_string).collect();
    assert!(
        shown
            .first()
            .is_some_and(|text| text.contains("broken-package/package.json: ")
                && !text.ends_with(": ")),
        "{shown:?}"
    );
    Ok(())
}

#[test]
fn attribute_and_slot_names_that_can_break_markup_are_reported_and_skipped() -> Test {
    let generated = Elements::new("tests/fixtures/invalid-names.json").generate()?;
    let found: Vec<&Diagnostic> = generated.diagnostics().collect();
    assert_eq!(
        found,
        [
            &Diagnostic::InvalidName {
                tag: "x-a".parse()?,
                name: "a onfocus=alert(1) b".to_owned(),
            },
            &Diagnostic::InvalidName {
                tag: "x-a".parse()?,
                name: "s\" onmouseover=\"alert(1)".to_owned(),
            },
        ]
    );
    // The public output is Rust source; the bad names have no setter.
    assert_eq!(
        methods(&generated.to_string(), "XA")?,
        ["new", "ok", "fine"]
    );
    Ok(())
}
