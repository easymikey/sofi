//! Rust names used by local components, resolved in the caller's scope.
use proc_macro2::{Span, TokenStream};
use quote::quote_spanned;
use syn::{
    Error, Ident, LitStr, Path, Result, Token, ext::IdentExt, parse::ParseStream, spanned::Spanned,
    token,
};

use crate::{attribute, parse};

#[derive(Clone)]
pub(crate) struct LocalPrefix {
    pub lit: LitStr,
    pub name: String,
    pub path: Option<Path>,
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
        .map_err(|_| Error::new(span, format_args!("`{text}` is not a valid Rust identifier")))?;
    name.set_span(span);
    Ok(name)
}

pub(crate) fn parse_binding(input: ParseStream<'_>) -> Result<LocalPrefix> {
    let (name, span) = if input.peek(LitStr) {
        let lit: LitStr = input.parse()?;
        (lit.value(), lit.span())
    } else if input.peek(Ident::peek_any) {
        let ident = input.call(Ident::parse_any)?;
        (ident.unraw().to_string(), ident.span())
    } else {
        return Err(input
            .error("expected a string literal or identifier for `local`, e.g. `local = \"app\"`"));
    };
    validate_prefix(&name, span)?;
    let path = input
        .peek(Token![=>])
        .then(|| {
            input.parse::<Token![=>]>()?;
            input.call(Path::parse_mod_style)
        })
        .transpose()?;
    if !input.is_empty() {
        return Err(input.error("unexpected token after local prefix"));
    }
    Ok(LocalPrefix { lit: LitStr::new(&name, span), name, path })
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

pub(crate) fn is_local_tag(tag: &str, local_prefix: Option<&LocalPrefix>) -> bool {
    local_prefix.and_then(|local| strip_scope_prefix(tag, &local.name)).is_some()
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

fn local_constructor(path: Option<&Path>, builder: &Ident, span: Span) -> TokenStream {
    if let Some(path) = path {
        quote_spanned! {span=> #path::#builder::new() }
    } else {
        quote_spanned! {span=> #builder::new() }
    }
}

pub(crate) fn constructor(
    tag: &str,
    span: Span,
    local_prefix: Option<&LocalPrefix>,
) -> Result<TokenStream> {
    if let Some((local, component)) = local_prefix
        .and_then(|local| strip_scope_prefix(tag, &local.name).map(|rest| (local, rest)))
    {
        let builder = builder_name(component, '-', span)?;
        return Ok(local_constructor(local.path.as_ref(), &builder, span));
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
    prop: &attribute::Name,
    assignment: attribute::Assignment,
    markup: &mut parse::Markup<'_>,
) -> Result<TokenStream> {
    let base = prop.text.replace('-', "_");
    let span = prop.tokens.span();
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
    let argument = if input.peek(token::Brace) {
        let inner;
        syn::braced!(inner in input);
        parse::template(markup.kit, &inner, markup.hints)?
    } else {
        attribute::value(input)?
    };
    Ok(quote_spanned! {span=> .#method(#argument) })
}

#[cfg(test)]
mod tests {
    use proc_macro2::Span;
    use quote::ToTokens;
    use rstest::rstest;

    use syn::parse::Parser;

    use crate::local::{LocalPrefix, builder_name, constructor, is_local_tag, parse_binding};

    fn local(prefix: &str, path: Option<&str>) -> LocalPrefix {
        LocalPrefix {
            lit: syn::LitStr::new(prefix, Span::call_site()),
            name: prefix.to_owned(),
            path: path.map(|p| syn::parse_str(p).unwrap()),
        }
    }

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
        let local_prefix = local_prefix.map(|prefix| local(prefix, None));
        assert_eq!(is_local_tag(tag, local_prefix.as_ref()), expected);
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
        let binding = local(prefix, None);
        let tokens = constructor(tag, Span::call_site(), Some(&binding)).unwrap();

        assert_eq!(tokens.to_string(), expected);
    }

    #[rstest]
    #[case::crate_path(
        "app-search-bar",
        "app",
        "crate::components",
        "crate :: components :: SearchBar :: new ()"
    )]
    #[case::nested_path(
        "app-badge",
        "app",
        "crate::views::kit",
        "crate :: views :: kit :: Badge :: new ()"
    )]
    #[case::self_path(
        "app-card",
        "app",
        "self::components",
        "self :: components :: Card :: new ()"
    )]
    #[case::overrides_ui_rule(
        "april-ui-card",
        "april-ui",
        "crate::components",
        "crate :: components :: Card :: new ()"
    )]
    #[case::other_ui_unchanged(
        "acme-ui-row",
        "april-ui",
        "crate::components",
        "acme_ui :: Row :: new ()"
    )]
    #[case::kit_unchanged("kit-notice", "app", "crate::components", "kit :: Notice :: new ()")]
    fn resolves_path_local_tag_constructors(
        #[case] tag: &str,
        #[case] prefix: &str,
        #[case] path: &str,
        #[case] expected: &str,
    ) {
        let binding = local(prefix, Some(path));
        let tokens = constructor(tag, Span::call_site(), Some(&binding)).unwrap();

        assert_eq!(tokens.to_string(), expected);
    }

    #[rstest]
    #[case::string_lit(r#""app""#, "app", None)]
    #[case::hyphenated_lit(r#""my-app""#, "my-app", None)]
    #[case::ident("app", "app", None)]
    #[case::with_crate_path(r#""app" => crate::components"#, "app", Some("crate :: components"))]
    #[case::ident_with_nested_path(
        "app => crate::views::kit",
        "app",
        Some("crate :: views :: kit")
    )]
    #[case::with_self_path(
        r#""april-ui" => self::components"#,
        "april-ui",
        Some("self :: components")
    )]
    fn parses_valid_local_prefixes(
        #[case] input: &str,
        #[case] expected: &str,
        #[case] expected_path: Option<&str>,
    ) {
        let parsed = parse_binding.parse_str(input).unwrap();

        assert_eq!(parsed.name, expected);
        assert_eq!(
            parsed.path.map(|path| path.to_token_stream().to_string()).as_deref(),
            expected_path
        );
    }

    #[rstest]
    #[case::empty(r#""""#)]
    #[case::leading_dash(r#""-app""#)]
    #[case::trailing_dash(r#""app-""#)]
    #[case::double_dash(r#""app--ui""#)]
    #[case::colon(r#""app:ui""#)]
    #[case::number("123")]
    #[case::extra_token(r#""app" extra"#)]
    #[case::missing_path(r#""app" =>"#)]
    #[case::trailing_colons(r#""app" => crate::components::"#)]
    #[case::extra_after_path(r#""app" => crate::components extra"#)]
    fn rejects_invalid_local_prefixes(#[case] input: &str) {
        assert!(parse_binding.parse_str(input).is_err());
    }
}
