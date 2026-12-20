//! Lower unknown hyphenated tags to caller-scope `maud::Render` builders.
use crate::{
    lower,
    parse::{self, Kit},
};
use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{
    Error, Ident, Result, Token, braced, parse::ParseStream, parse_str, spanned::Spanned, token,
};

/// `danger-button` -> `DangerButton`.
fn pascal_case(segments: &str) -> String {
    segments
        .split('-')
        .filter(|segment| !segment.is_empty())
        .flat_map(|segment| {
            let mut chars = segment.chars();
            chars.next().into_iter().flat_map(char::to_uppercase).chain(chars)
        })
        .collect()
}
/// `aria-label` -> `aria_label`.
fn snake_case(name: &str) -> String {
    name.replace('-', "_")
}
fn ident(text: &str, span: Span) -> Result<Ident> {
    parse_str::<Ident>(text)
        .map(|mut ident| {
            ident.set_span(span);
            ident
        })
        .map_err(|_| Error::new(span, format!("`{text}` is not a valid Rust identifier")))
}
pub(super) fn element(
    kit: &mut Kit,
    input: ParseStream<'_>,
    tag: &str,
    name_tokens: &TokenStream,
) -> Result<TokenStream> {
    let span = name_tokens.span();
    let (module, rest) = tag.split_once('-').unwrap_or((tag, ""));
    let module = ident(module, span)?;
    let ty = ident(&pascal_case(rest), span)?;
    let mut shorthand_id = false;
    let attrs = std::iter::from_fn(|| {
        (!input.peek(token::Brace) && !input.peek(Token![;]))
            .then(|| attribute(input, &mut shorthand_id))
    })
    .collect::<Result<TokenStream>>()?;
    let children = if input.peek(token::Brace) {
        children(kit, input)?
    } else {
        input.parse::<Token![;]>()?;
        TokenStream::new()
    };
    Ok(quote_spanned! {span=> (::maud::Render::render(&#module::#ty::new() #attrs #children)) })
}
fn children(kit: &mut Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    let inner;
    braced!(inner in input);
    if inner.is_empty() {
        return Ok(TokenStream::new());
    }
    let body = parse::body(kit, &inner)?;
    Ok(quote! { .children(::maud::html! { #body }) })
}
fn attribute(input: ParseStream<'_>, shorthand_id: &mut bool) -> Result<TokenStream> {
    if input.peek(Token![.]) {
        return class(input);
    }
    if input.peek(Token![#]) {
        return id(input, shorthand_id);
    }
    let (key, tokens) = lower::name(input)?;
    let span = tokens.span();
    if forwarded(&key) {
        return pass_through(input, &tokens, &key);
    }
    let method = ident(&snake_case(&key), span)?;
    if input.parse::<Option<Token![=]>>()?.is_none() {
        return Ok(quote_spanned! {span=> .#method() });
    }
    let arg = if input.peek(token::Bracket) {
        let expr = lower::bracket(input)?;
        quote! { #expr }
    } else {
        lower::value(input)?
    };
    Ok(quote_spanned! {span=> .#method(#arg) })
}
/// Raw attributes go to the component's generic `attr*` setters; `id` and `class` keep their own.
fn forwarded(key: &str) -> bool {
    lower::raw(key) && !matches!(key, "id" | "class")
}
/// `k=v` -> `.attr(k, v)`, `k=[opt]` -> `.attr_optional(k, opt)`, `k` / `k[on]` -> `.attr_flag(k, on)`.
fn pass_through(input: ParseStream<'_>, tokens: &TokenStream, key: &str) -> Result<TokenStream> {
    let span = tokens.span();
    let has_value = input.parse::<Option<Token![=]>>()?.is_some();
    #[cfg(feature = "experimental-htmx")]
    crate::htmx::validate(input, tokens, key, has_value)?;
    if !has_value {
        let enabled = flag_condition(input)?;
        return Ok(quote_spanned! {span=> .attr_flag(#key, #enabled) });
    }
    if input.peek(token::Bracket) {
        let expr = lower::bracket(input)?;
        return Ok(quote_spanned! {span=> .attr_optional(#key, #expr) });
    }
    let value = lower::value(input)?;
    Ok(quote_spanned! {span=> .attr(#key, #value) })
}
/// `[cond]` after a bare name, or `true`.
fn flag_condition(input: ParseStream<'_>) -> Result<TokenStream> {
    if !input.peek(token::Bracket) {
        return Ok(quote! { true });
    }
    let expr = lower::bracket(input)?;
    Ok(quote! { #expr })
}
fn id(input: ParseStream<'_>, shorthand_id: &mut bool) -> Result<TokenStream> {
    if core::mem::replace(shorthand_id, true) {
        return Err(input.error("duplicate shorthand id on custom element"));
    }
    input.parse::<Token![#]>()?;
    let (id, tokens) = lower::name(input)?;
    let span = tokens.span();
    Ok(quote_spanned! {span=> .id(#id) })
}
fn class(input: ParseStream<'_>) -> Result<TokenStream> {
    input.parse::<Token![.]>()?;
    let (class, tokens) = lower::name(input)?;
    let span = tokens.span();
    if input.peek(token::Bracket) {
        let enabled = lower::bracket(input)?;
        return Ok(quote_spanned! {span=> .class_if(#class, #enabled) });
    }
    Ok(quote_spanned! {span=> .class(#class) })
}
#[cfg(test)]
mod tests {
    use super::{pascal_case, snake_case};

    #[test]
    fn pascal_joins_segments() {
        assert_eq!(pascal_case("danger-button"), "DangerButton");
        assert_eq!(pascal_case("notice"), "Notice");
        assert_eq!(pascal_case("a--b-"), "AB");
        assert_eq!(pascal_case(""), "");
    }
    #[test]
    fn snake_replaces_hyphens() {
        assert_eq!(snake_case("aria-label"), "aria_label");
        assert_eq!(snake_case("hx-target"), "hx_target");
        assert_eq!(snake_case("solid"), "solid");
    }
}
