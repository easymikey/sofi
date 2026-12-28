//! Rust names used by local components, resolved in the caller's scope.
use proc_macro2::{Span, TokenStream};
use quote::quote_spanned;
use syn::{Error, Ident, LitStr, Result, ext::IdentExt, parse::ParseStream, token};

use crate::attribute;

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
        .map_err(|_| Error::new(span, format_args!("`{text}` is not a valid Rust identifier")))?;
    name.set_span(span);
    Ok(name)
}

pub(crate) fn parse_prefix(input: ParseStream<'_>) -> Result<LitStr> {
    let (value, span) = if input.peek(LitStr) {
        let lit: LitStr = input.parse()?;
        (lit.value(), lit.span())
    } else if input.peek(Ident::peek_any) {
        let ident = input.call(Ident::parse_any)?;
        (ident.unraw().to_string(), ident.span())
    } else {
        return Err(input
            .error("expected a string literal or identifier for `local`, e.g. `local = \"app\"`"));
    };
    if !input.is_empty() {
        return Err(input.error("unexpected token after local prefix"));
    }
    validate_prefix(&value, span)?;
    Ok(LitStr::new(&value, span))
}

fn validate_prefix(prefix: &str, span: Span) -> Result<()> {
    let valid = !prefix.is_empty()
        && !prefix.starts_with('-')
        && !prefix.ends_with('-')
        && !prefix.contains("--")
        && prefix.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if valid {
        return Ok(());
    }
    Err(Error::new(
        span,
        format!(
            "invalid local prefix `{prefix}`; expected a non-empty tag prefix such as `\"app\"`"
        ),
    ))
}

fn strip_scope_prefix<'a>(tag: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = tag.strip_prefix(prefix)?.strip_prefix('-')?;
    (!rest.is_empty() && !rest.starts_with('-')).then_some(rest)
}

pub(crate) fn is_local_tag(tag: &str, local_prefix: Option<&str>) -> bool {
    local_prefix.and_then(|prefix| strip_scope_prefix(tag, prefix)).is_some()
        || tag.strip_prefix("kit-").is_some_and(|rest| !rest.is_empty())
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

pub(crate) fn constructor(
    tag: &str,
    span: Span,
    local_prefix: Option<&str>,
) -> Result<TokenStream> {
    if let Some(component) = local_prefix.and_then(|prefix| strip_scope_prefix(tag, prefix)) {
        let builder = builder_name(component, '-', span)?;
        return Ok(quote_spanned! {span=> #builder::new() });
    }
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

    use syn::parse::Parser;

    use crate::local::{builder_name, constructor, is_local_tag, parse_prefix};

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
        assert_eq!(is_local_tag(tag, None), expected);
    }

    #[rstest]
    #[case::app_action("app-action-button", Some("app"), true)]
    #[case::app_single("app-badge", Some("app"), true)]
    #[case::hyphenated_prefix("my-app-card", Some("my-app"), true)]
    #[case::partial_prefix("applet-button", Some("app"), false)]
    #[case::empty_rest("app-", Some("app"), false)]
    #[case::double_dash("app--button", Some("app"), false)]
    #[case::still_matches_kit("kit-button", Some("app"), true)]
    fn recognizes_configured_local_prefix(
        #[case] tag: &str,
        #[case] local_prefix: Option<&str>,
        #[case] expected: bool,
    ) {
        assert_eq!(is_local_tag(tag, local_prefix), expected);
    }

    #[rstest]
    #[case::kit("kit-danger-button", "kit :: DangerButton :: new ()")]
    #[case::compound_kit("acme-kit-document-table", "acme_kit :: DocumentTable :: new ()")]
    #[case::compound_ui("acme-ui-setting-row", "acme_ui :: SettingRow :: new ()")]
    #[case::multi_segment("my-app-kit-card", "my_app_kit :: Card :: new ()")]
    #[case::module_prefix("widgets-label", "widgets :: Label :: new ()")]
    fn resolves_local_tag_constructors(#[case] tag: &str, #[case] expected: &str) {
        let tokens = constructor(tag, Span::call_site(), None).unwrap();

        assert_eq!(tokens.to_string(), expected);
    }

    #[rstest]
    #[case::app_action("app-action-button", "app", "ActionButton :: new ()")]
    #[case::app_single("app-badge", "app", "Badge :: new ()")]
    #[case::hyphenated_prefix("my-app-search-bar", "my-app", "SearchBar :: new ()")]
    #[case::kit_unchanged("kit-notice", "app", "kit :: Notice :: new ()")]
    #[case::compound_kit_unchanged("store-kit-card", "app", "store_kit :: Card :: new ()")]
    #[case::compound_ui_unchanged("acme-ui-row", "app", "acme_ui :: Row :: new ()")]
    fn resolves_scope_local_tag_constructors(
        #[case] tag: &str,
        #[case] prefix: &str,
        #[case] expected: &str,
    ) {
        let tokens = constructor(tag, Span::call_site(), Some(prefix)).unwrap();

        assert_eq!(tokens.to_string(), expected);
    }

    #[rstest]
    #[case::string_lit(r#""app""#, "app")]
    #[case::hyphenated_lit(r#""my-app""#, "my-app")]
    #[case::ident("app", "app")]
    fn parses_valid_local_prefixes(#[case] input: &str, #[case] expected: &str) {
        let parsed = parse_prefix.parse_str(input).unwrap();

        assert_eq!(parsed.value(), expected);
    }

    #[rstest]
    #[case::empty(r#""""#)]
    #[case::leading_dash(r#""-app""#)]
    #[case::trailing_dash(r#""app-""#)]
    #[case::double_dash(r#""app--ui""#)]
    #[case::colon(r#""app:ui""#)]
    #[case::number("123")]
    #[case::extra_token(r#""app" extra"#)]
    fn rejects_invalid_local_prefixes(#[case] input: &str) {
        parse_prefix.parse_str(input).unwrap_err();
    }
}
