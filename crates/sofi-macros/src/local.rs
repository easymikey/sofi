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
    assigned: bool,
) -> Result<TokenStream> {
    let base = prop.replace('-', "_");
    if !assigned {
        return unassigned_setter(input, &base, span);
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

    use crate::local::builder_name;

    #[test]
    fn tag_and_function_names_agree() {
        let span = Span::call_site();
        assert_eq!(builder_name("danger-button", '-', span).unwrap(), "DangerButton");
        assert_eq!(builder_name("danger_button", '_', span).unwrap(), "DangerButton");
        assert_eq!(builder_name("a--b-", '-', span).unwrap(), "AB");
    }
}
