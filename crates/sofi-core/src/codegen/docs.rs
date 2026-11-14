//! Doc comments and deprecation attributes.

use std::collections::BTreeSet;

use super::{Deprecated, Element, Named, TokenStream, quote};

/// `#[doc]` attributes for the lines of `description`, none when absent.
#[must_use]
pub fn docs(description: Option<&str>) -> Option<TokenStream> {
    let lines = description?.replace("\r\n", "\n").replace('\r', "\n");
    let lines =
        lines.lines().map(|line| if line.is_empty() { String::new() } else { format!(" {line}") });
    Some(quote! { #(#[doc = #lines])* })
}

/// A `# title` doc section listing `items`, none when there are none.
fn section(title: &str, items: &[(&str, &str)]) -> Option<String> {
    (!items.is_empty()).then(|| {
        let lines: Vec<String> = items
            .iter()
            .map(|(name, description)| match (*name, *description) {
                ("", "") => "- default".to_owned(),
                ("", text) => format!("- default: {text}"),
                (name, "") => format!("- `{name}`"),
                (name, text) => format!("- `{name}`: {text}"),
            })
            .collect();
        format!("# {title}\n\n{}", lines.join("\n"))
    })
}

/// The element rustdoc: summary, description, then lists of its slots,
/// events, CSS custom properties, CSS parts and methods.
pub(super) fn element_docs(element: &Element) -> Option<TokenStream> {
    let style = &element.style;
    let events: Vec<(&str, &str)> = element
        .events
        .iter()
        .map(|event| {
            let description = event.description.as_deref().unwrap_or_default();
            (event.name.as_str(), description.lines().next().unwrap_or_default().trim())
        })
        .collect();
    let css_properties: Vec<(&str, &str)> = style
        .css_properties
        .iter()
        .map(|item| (item.name.as_str(), item.description.as_str()))
        .collect();
    let blocks: Vec<String> = [
        element.summary.clone(),
        element.description.clone(),
        section("Slots", &pairs(&style.slots)),
        section("Events", &events),
        section("CSS custom properties", &css_properties),
        section("CSS parts", &pairs(&style.parts)),
        section("Methods", &pairs(&element.methods)),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!blocks.is_empty()).then(|| docs(Some(&blocks.join("\n\n")))).flatten()
}

/// Name and description pairs of `list`.
pub(super) fn pairs(list: &[Named]) -> Vec<(&str, &str)> {
    list.iter().map(|item| (item.name.as_str(), item.description.as_str())).collect()
}

/// `#[deprecated]` for a manifest `deprecated`, with its note when it has one.
pub(super) fn deprecation(deprecated: Option<&Deprecated>) -> Option<TokenStream> {
    match deprecated? {
        Deprecated::Flag(false) => None,
        Deprecated::Note(note) if note == "false" => None,
        Deprecated::Flag(true) => Some(quote! { #[deprecated] }),
        Deprecated::Note(note) if note == "true" || note.trim().is_empty() => {
            Some(quote! { #[deprecated] })
        }
        Deprecated::Note(note) => Some(quote! { #[deprecated(note = #note)] }),
    }
}

/// Whether `attrs` hold a `#[deprecated]`.
fn is_deprecated(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("deprecated"))
}

/// Whether `element` is deprecated or has a deprecated attribute: its impls
/// use the marked items and carry `#[allow(deprecated)]`.
pub(super) fn touches_deprecated(element: &Element) -> bool {
    deprecation(element.deprecated.as_ref()).is_some()
        || element
            .attributes
            .iter()
            .any(|attribute| deprecation(attribute.deprecated.as_ref()).is_some())
}

/// The name of `item` when it is a struct or enum that is deprecated or has a
/// deprecated field or variant.
fn marked_name(item: &syn::Item) -> Option<String> {
    if let syn::Item::Struct(item) = item {
        let fields = item.fields.iter().any(|field| is_deprecated(&field.attrs));
        return (is_deprecated(&item.attrs) || fields).then(|| item.ident.to_string());
    }
    if let syn::Item::Enum(item) = item {
        let variants = item.variants.iter().any(|variant| is_deprecated(&variant.attrs));
        return (is_deprecated(&item.attrs) || variants).then(|| item.ident.to_string());
    }
    None
}

/// `item` with `#[allow(deprecated)]` when it is an `impl` of a `marked` type.
fn allowed(item: syn::Item, marked: &BTreeSet<String>) -> syn::Item {
    let syn::Item::Impl(item) = item else {
        return item;
    };
    let touches = matches!(
        &*item.self_ty,
        syn::Type::Path(ty) if ty
            .path
            .segments
            .last()
            .is_some_and(|segment| marked.contains(&segment.ident.to_string()))
    );
    let allow: syn::Attribute = syn::parse_quote!(#[allow(deprecated)]);
    syn::Item::Impl(if touches {
        syn::ItemImpl { attrs: item.attrs.into_iter().chain([allow]).collect(), ..item }
    } else {
        item
    })
}

/// `file` with `#[allow(deprecated)]` on each `impl` of a struct or enum that
/// is deprecated or has a deprecated field or variant: those impls use the
/// marked items themselves, so only the user's own uses warn.
pub(super) fn allow_deprecated(file: syn::File) -> syn::File {
    let marked: BTreeSet<String> = file.items.iter().filter_map(marked_name).collect();
    let items = file.items.into_iter().map(|item| allowed(item, &marked)).collect();
    syn::File { items, ..file }
}
