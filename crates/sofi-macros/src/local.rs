//! Rust names used by local components, resolved in the caller's scope.
use proc_macro2::{Span, TokenStream};
use quote::quote_spanned;
use syn::{Error, Ident, Result, parse_str, spanned::Spanned};

#[derive(Debug, thiserror::Error)]
#[error("`{text}` is not a valid Rust identifier")]
struct InvalidIdentifier<'a> {
    text: &'a str,
    #[source]
    source: Error,
}

pub(crate) fn pascal_case(segments: &str, separator: char) -> String {
    segments
        .split(separator)
        .flat_map(|segment| {
            segment.chars().take(1).flat_map(char::to_uppercase).chain(segment.chars().skip(1))
        })
        .collect()
}

pub(crate) fn ident(text: &str, span: Span) -> Result<Ident> {
    let mut name = parse_str::<Ident>(text)
        .map_err(|source| Error::new(span, InvalidIdentifier { text, source }))?;
    name.set_span(span);
    Ok(name)
}

pub(crate) fn constructor(tag: &str, tokens: &TokenStream) -> Result<TokenStream> {
    let span = tokens.span();
    let (module, component) =
        tag.split_once('-').ok_or_else(|| Error::new(span, "expected a hyphenated tag"))?;
    let module = ident(module, span)?;
    let ty = ident(&pascal_case(component, '-'), span)?;
    Ok(quote_spanned! {span=> #module::#ty::new() })
}

pub(crate) fn setter(
    input: syn::parse::ParseStream<'_>,
    key: &str,
    span: Span,
    has_value: bool,
) -> Result<TokenStream> {
    let method = ident(&key.replace('-', "_"), span)?;
    let argument = match (has_value, input.peek(syn::token::Bracket)) {
        (false, _) => TokenStream::new(),
        (true, true) => quote::ToTokens::into_token_stream(crate::attribute::bracket(input)?),
        (true, false) => crate::attribute::value(input)?,
    };
    Ok(quote_spanned! {span=> .#method(#argument) })
}

#[cfg(test)]
mod tests {
    use crate::local::pascal_case;

    #[test]
    fn tag_and_function_names_agree() {
        assert_eq!(pascal_case("danger-button", '-'), "DangerButton");
        assert_eq!(pascal_case("danger_button", '_'), "DangerButton");
        assert_eq!(pascal_case("a--b-", '-'), "AB");
    }
}
