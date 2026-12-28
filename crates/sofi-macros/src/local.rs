//! Rust names used by local components, resolved in the caller's scope.
use proc_macro2::{Span, TokenStream};
use quote::quote_spanned;
use syn::{Error, Ident, Result, parse::ParseStream, token};

use crate::attribute;

#[derive(Debug, thiserror::Error)]
#[error("`{text}` is not a valid Rust identifier")]
struct InvalidIdentifier<'a> {
    text: &'a str,
    #[source]
    source: Error,
}

pub(crate) fn builder_name(name: &str, separator: char, span: Span) -> Result<Ident> {
    let pascal: String = name
        .split(separator)
        .flat_map(|segment| {
            segment.chars().take(1).flat_map(char::to_uppercase).chain(segment.chars().skip(1))
        })
        .collect();
    ident(&pascal, span)
}

fn ident(text: &str, span: Span) -> Result<Ident> {
    let mut name = syn::parse_str::<Ident>(text)
        .map_err(|source| Error::new(span, InvalidIdentifier { text, source }))?;
    name.set_span(span);
    Ok(name)
}

pub(crate) fn is_local_tag(tag: &str) -> bool {
    tag.strip_prefix("kit-").is_some_and(|rest| !rest.is_empty())
        || split_compound_namespace(tag).is_some()
}

fn split_compound_namespace(tag: &str) -> Option<(String, &str)> {
    split_namespace_marker(tag, "-kit-", "_kit")
        .or_else(|| split_namespace_marker(tag, "-ui-", "_ui"))
}

fn split_namespace_marker<'a>(
    tag: &'a str,
    marker: &str,
    suffix: &str,
) -> Option<(String, &'a str)> {
    let (prefix, component) = tag.split_once(marker)?;
    let valid_prefix = !prefix.is_empty()
        && !prefix.starts_with('-')
        && !prefix.ends_with('-')
        && !prefix.contains("--");
    if !valid_prefix || component.is_empty() || component.starts_with('-') {
        return None;
    }
    Some((format!("{}{suffix}", prefix.replace('-', "_")), component))
}

pub(crate) fn constructor(tag: &str, span: Span) -> Result<TokenStream> {
    let (module_name, component) = split_compound_namespace(tag)
        .or_else(|| tag.split_once('-').map(|(module, component)| (module.to_owned(), component)))
        .ok_or_else(|| Error::new(span, "expected a hyphenated tag"))?;
    let module = ident(&module_name, span)?;
    let builder = builder_name(component, '-', span)?;
    Ok(quote_spanned! {span=> #module::#builder::new() })
}

fn unassigned_setter(input: ParseStream<'_>, base: &str, span: Span) -> Result<TokenStream> {
    let has_q = input.peek(syn::Token![?]) && input.peek2(token::Bracket);
    if has_q {
        input.parse::<syn::Token![?]>()?;
    }
    if !has_q && !input.peek(token::Bracket) {
        let method = ident(base, span)?;
        return Ok(quote_spanned! {span=> .#method() });
    }
    let method = ident(&format!("{base}_if"), span)?;
    let cond = attribute::bracket(input)?;
    Ok(quote_spanned! {span=> .#method(#cond) })
}

pub(crate) fn prop_setter(
    input: ParseStream<'_>,
    prop: &str,
    span: Span,
    assignment: attribute::Assignment,
) -> Result<TokenStream> {
    let base = prop.replace('-', "_");
    match assignment {
        attribute::Assignment::Bare => return unassigned_setter(input, &base, span),
        attribute::Assignment::Assigned => {}
    }
    if input.peek(token::Bracket) {
        let method = ident(&format!("{base}_opt"), span)?;
        let opt = attribute::bracket(input)?;
        return Ok(quote_spanned! {span=> .#method(#opt) });
    }
    let method = ident(&base, span)?;
    let argument = attribute::value(input)?;
    Ok(quote_spanned! {span=> .#method(#argument) })
}

#[cfg(test)]
mod tests {
    use proc_macro2::Span;
    use rstest::rstest;

    use crate::local::{builder_name, constructor, is_local_tag};

    #[rstest]
    #[case::kebab("danger-button", '-', "DangerButton")]
    #[case::snake("danger_button", '_', "DangerButton")]
    #[case::empty_segments("a--b-", '-', "AB")]
    fn normalizes_builder_names(#[case] name: &str, #[case] sep: char, #[case] expected: &str) {
        let ident = builder_name(name, sep, Span::call_site()).unwrap();

        assert_eq!(ident, expected);
    }

    #[rstest]
    #[case::kit_prefix("kit-button", true)]
    #[case::compound_kit("acme-kit-document-table", true)]
    #[case::compound_ui("acme-ui-danger-button", true)]
    #[case::multi_segment_kit("my-app-kit-card", true)]
    #[case::multi_segment_ui("my-app-ui-row", true)]
    #[case::bound_ui_prefix("ui-button", false)]
    #[case::partial_suffix("tui-button", false)]
    #[case::empty_kit_component("kit-", false)]
    #[case::leading_dash_kit("-kit-a", false)]
    #[case::trailing_empty_kit("a-kit-", false)]
    #[case::double_dash_prefix("a--kit-b", false)]
    #[case::leading_dash_ui("-ui-a", false)]
    #[case::trailing_empty_ui("a-ui-", false)]
    #[case::native_tag("button", false)]
    fn recognizes_local_tag_prefixes(#[case] tag: &str, #[case] expected: bool) {
        assert_eq!(is_local_tag(tag), expected);
    }

    #[rstest]
    #[case::kit("kit-danger-button", "kit :: DangerButton :: new ()")]
    #[case::compound_kit("acme-kit-document-table", "acme_kit :: DocumentTable :: new ()")]
    #[case::compound_ui("acme-ui-setting-row", "acme_ui :: SettingRow :: new ()")]
    #[case::multi_segment("my-app-kit-card", "my_app_kit :: Card :: new ()")]
    #[case::module_prefix("widgets-label", "widgets :: Label :: new ()")]
    fn resolves_local_tag_constructors(#[case] tag: &str, #[case] expected: &str) {
        let tokens = constructor(tag, Span::call_site()).unwrap();

        assert_eq!(tokens.to_string(), expected);
    }
}
