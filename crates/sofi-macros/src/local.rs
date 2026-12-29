//! Rust names used by local components, resolved in the caller's scope.
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote_spanned};
use syn::{Error, Ident, Result, parse::ParseStream, spanned::Spanned, token};

use crate::{attribute, parse};

pub(crate) fn builder_name(name: &str, separator: char, span: Span) -> Result<Ident> {
    let pascal: String = name
        .split(separator)
        .flat_map(|segment| {
            segment.chars().take(1).flat_map(char::to_uppercase).chain(segment.chars().skip(1))
        })
        .collect();
    ident(&pascal, span)
}

pub(crate) fn ident(text: &str, span: Span) -> Result<Ident> {
    let invalid = || Error::new(span, format_args!("`{text}` is not a valid Rust identifier"));
    let mut name = match text {
        "self" | "Self" | "super" | "crate" | "_" => return Err(invalid()),
        // `syn` accepts this Rust 2024 keyword as a plain identifier.
        "gen" => syn::parse_str::<Ident>("r#gen"),
        _ => syn::parse_str(text).or_else(|_| syn::parse_str(&format!("r#{text}"))),
    }
    .map_err(|_| invalid())?;
    name.set_span(span);
    Ok(name)
}

pub(crate) fn rust_name(name: &attribute::Name) -> Result<Ident> {
    ident(&name.text.replace('-', "_"), name.tokens.span())
}

pub(crate) fn constructor(name: &attribute::Name) -> Result<TokenStream> {
    let func = rust_name(name)?;
    let span = name.tokens.span();
    Ok(quote_spanned! {span=> #func() })
}

// Pass the identifier explicitly so `format_ident!` strips `r#` and inherits its span.
pub(crate) fn flag_helper(name: &Ident) -> Ident {
    format_ident!("{}_if", name)
}

pub(crate) fn optional_helper(name: &Ident) -> Ident {
    format_ident!("{}_opt", name)
}

fn unassigned_setter(input: ParseStream<'_>, method: &Ident) -> Result<TokenStream> {
    let span = method.span();
    let has_q = input.peek(syn::Token![?]) && input.peek2(token::Bracket);
    if has_q {
        input.parse::<syn::Token![?]>()?;
    }
    if !has_q && !input.peek(token::Bracket) {
        return Ok(quote_spanned! {span=> .#method() });
    }
    let method = flag_helper(method);
    let cond = attribute::bracket(input)?;
    Ok(quote_spanned! {span=> .#method(#cond) })
}

pub(crate) fn children(runtime: &Ident, span: Span, value: &TokenStream) -> TokenStream {
    quote_spanned! {span=>
        .__sofi_owned_children(
            #value,
            |__sofi_child| {
                use #runtime::components::IntoMarkup as _;
                __sofi_child.__sofi_into_markup()
            },
            |__sofi_builder, __sofi_body| __sofi_builder.children(__sofi_body),
        )
    }
}

pub(crate) fn prop_setter(
    input: ParseStream<'_>,
    method: &Ident,
    attr: &attribute::NamedAttribute<'_>,
    markup: &mut parse::Markup<'_>,
) -> Result<TokenStream> {
    let span = method.span();
    if attr.assignment == attribute::Assignment::Bare {
        return unassigned_setter(input, method);
    }
    if input.peek(token::Bracket) {
        let method = optional_helper(method);
        let opt = attribute::bracket(input)?;
        return Ok(quote_spanned! {span=> .#method(#opt) });
    }
    let argument = if attr.key != "style" && input.peek(token::Brace) {
        let inner;
        syn::braced!(inner in input);
        parse::template(markup.kit, &inner, markup.hints)?
    } else {
        attribute::checked_value(input, attr.key, markup.parent)?
    };
    if method == "children" {
        return Ok(children(&markup.kit.runtime, span, &argument));
    }
    Ok(quote_spanned! {span=> .#method(#argument) })
}

#[cfg(test)]
mod tests {
    use proc_macro2::Span;
    use rstest::rstest;
    use syn::parse::Parser;

    use crate::{
        attribute::Name,
        local::{builder_name, constructor},
    };

    #[rstest]
    #[case::kebab("danger-button", '-', "DangerButton")]
    #[case::snake("danger_button", '_', "DangerButton")]
    #[case::empty_segments("a--b-", '-', "AB")]
    fn normalizes_builder_names(#[case] name: &str, #[case] sep: char, #[case] expected: &str) {
        let ident = builder_name(name, sep, Span::call_site()).unwrap();

        assert_eq!(ident, expected);
    }

    #[rstest]
    #[case::page_layout("page-layout", "page_layout ()")]
    #[case::multi_segment("app-action-button", "app_action_button ()")]
    #[case::kit("kit-danger-button", "kit_danger_button ()")]
    #[case::compound("acme-ui-setting-row", "acme_ui_setting_row ()")]
    fn resolves_local_tag_constructors(#[case] tag: &str, #[case] expected: &str) {
        let name = Name::markup.parse_str(tag).unwrap();
        let tokens = constructor(&name).unwrap();

        assert_eq!(tokens.to_string(), expected);
    }

    #[test]
    fn rejects_invalid_rust_identifier_tags() {
        let name = Name::markup.parse_str("a:b-c").unwrap();
        constructor(&name).unwrap_err();
    }
}
