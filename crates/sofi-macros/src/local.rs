//! Rust names used by local components, resolved in the caller's scope.
use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, quote_spanned};
use syn::{Error, Ident, Result, parse::ParseStream, token};

use crate::attribute;

#[derive(Debug, thiserror::Error)]
#[error("`{text}` is not a valid Rust identifier")]
struct InvalidIdentifier<'a> {
    text: &'a str,
    #[source]
    source: Error,
}

/// Uses the same builder spelling for a `kit-*` tag and its render function.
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

pub(crate) fn constructor(tag: &str, span: Span) -> Result<TokenStream> {
    let (module, component) =
        tag.split_once('-').ok_or_else(|| Error::new(span, "expected a hyphenated tag"))?;
    let module = ident(module, span)?;
    let builder = builder_name(component, '-', span)?;
    Ok(quote_spanned! {span=> #module::#builder::new() })
}

pub(crate) fn prop_setter(
    input: ParseStream<'_>,
    prop: &str,
    span: Span,
    assigned: bool,
) -> Result<TokenStream> {
    let method = ident(&prop.replace('-', "_"), span)?;
    let argument = match (assigned, input.peek(token::Bracket)) {
        (false, _) => TokenStream::new(),
        (true, true) => attribute::bracket(input)?.into_token_stream(),
        (true, false) => attribute::value(input)?,
    };
    Ok(quote_spanned! {span=> .#method(#argument) })
}

#[cfg(test)]
mod tests {
    use proc_macro2::Span;

    use crate::local::builder_name;

    #[test]
    fn tag_and_function_names_agree() {
        let span = Span::call_site();
        assert_eq!(builder_name("danger-button", '-', span).unwrap(), "DangerButton");
        assert_eq!(builder_name("danger_button", '_', span).unwrap(), "DangerButton");
        assert_eq!(builder_name("a--b-", '-', span).unwrap(), "AB");
    }
}
