//! Doc comments and deprecation attributes.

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
