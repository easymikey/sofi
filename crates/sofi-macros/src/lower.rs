//! Lower custom elements to the exact types and setters allocated by codegen.
use crate::parse::{self, Element, Kit};
use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote, quote_spanned};
use syn::{
    Error, Expr, Ident, Lit, LitInt, LitStr, Result, Token, braced, bracketed, ext::IdentExt,
    parenthesized, parse::ParseStream, spanned::Spanned, token,
};

pub(super) fn name(input: ParseStream<'_>) -> Result<(String, TokenStream)> {
    if !fragment(input) {
        return Err(input.error("expected a Maud name"));
    }
    let first = input.parse::<TokenTree>()?;
    let tail = std::iter::from_fn(|| {
        (input.peek(Token![-]) || input.peek(Token![:])).then(|| name_tail(input))
    })
    .collect::<Result<TokenStream>>()?;
    let tokens = quote! { #first #tail };
    let text = tokens.clone().into_iter().map(spelling).collect();
    Ok((text, tokens))
}
fn spelling(token: TokenTree) -> String {
    let TokenTree::Literal(literal) = token else { return token.to_string() };
    syn::parse2::<LitStr>(literal.to_token_stream())
        .map(|s| s.value())
        .unwrap_or_else(|_| literal.to_string())
}
fn fragment(input: ParseStream<'_>) -> bool {
    input.peek(Ident::peek_any) || input.peek(LitStr) || input.peek(LitInt)
}
fn name_tail(input: ParseStream<'_>) -> Result<TokenStream> {
    let sep = input.parse::<TokenTree>()?;
    let part = fragment(input).then(|| input.parse::<TokenTree>()).transpose()?;
    Ok(quote! { #sep #part })
}
fn class(input: ParseStream<'_>) -> Result<String> {
    input.parse::<Token![.]>()?;
    Ok(name(input)?.0)
}
fn classes(input: ParseStream<'_>) -> Result<TokenStream> {
    let names = std::iter::from_fn(|| input.peek(Token![.]).then(|| class(input)))
        .collect::<Result<Vec<_>>>()?
        .join(" ");
    Ok(quote! { .attr("class", #names) })
}
fn raw(key: &str) -> bool {
    matches!(key, "id" | "class" | "style" | "role" | "slot")
        || ["data-", "aria-", "hx-"].iter().any(|prefix| key.starts_with(prefix))
        || key
            .strip_prefix("on")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase()))
}
pub(super) fn element(
    kit: &Kit,
    input: ParseStream<'_>,
    tag: &str,
    name_tokens: &TokenStream,
) -> Result<TokenStream> {
    let schema = kit.tags.get(tag).ok_or_else(|| {
        Error::new_spanned(name_tokens, format!("unknown custom element `{tag}`"))
    })?;
    let mut shorthand_id = false;
    let attrs = std::iter::from_fn(|| {
        (!input.peek(token::Brace) && !input.peek(Token![;]))
            .then(|| attribute(input, schema, tag, &mut shorthand_id))
    })
    .collect::<Result<TokenStream>>()?;
    let children = if input.peek(token::Brace) {
        children(kit, input)?
    } else {
        input.parse::<Token![;]>()?;
        TokenStream::new()
    };
    let span = name_tokens.span();
    let path = &kit.path;
    let ty = &schema.ty;
    Ok(quote_spanned! {span=> (#path::#ty::new() #attrs #children) })
}
fn children(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    let inner;
    braced!(inner in input);
    if inner.is_empty() {
        return Ok(TokenStream::new());
    }
    let body = parse::body(kit, &inner)?;
    Ok(quote! { .children(::maud::html! { #body }) })
}
fn attribute(
    input: ParseStream<'_>,
    schema: &Element,
    tag: &str,
    shorthand_id: &mut bool,
) -> Result<TokenStream> {
    if input.peek(Token![.]) {
        return classes(input);
    }
    if input.peek(Token![#]) && core::mem::replace(shorthand_id, true) {
        return Err(input.error("duplicate shorthand id on custom element"));
    }
    if input.peek(Token![#]) {
        input.parse::<Token![#]>()?;
        let id = name(input)?.0;
        return Ok(quote! { .attr("id", #id) });
    }
    let (key, tokens) = name(input)?;
    let span = tokens.span();
    let has_value = input.parse::<Option<Token![=]>>()?.is_some();
    if raw(&key) && (!has_value || input.peek(token::Bracket)) {
        return Err(Error::new(
            span,
            "passthrough attribute needs a literal or parenthesized value",
        ));
    }
    if raw(&key) {
        let value = value(input)?;
        return Ok(quote_spanned! {span=> .attr(#key,#value) });
    }
    let mut method = schema
        .attrs
        .get(&key)
        .ok_or_else(|| {
            Error::new_spanned(&tokens, format!("unknown attribute `{key}` on `{tag}`"))
        })?
        .clone();
    method.set_span(span);
    let arg = if has_value {
        value(input)?
    } else {
        quote! { true }
    };
    Ok(quote! { .#method(#arg) })
}
fn value(input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(token::Bracket) {
        let inner;
        bracketed!(inner in input);
        let flag = inner.parse::<Expr>()?;
        return Ok(quote! { ::core::convert::identity::<::core::primitive::bool>(#flag) });
    }
    if input.peek(token::Paren) {
        let inner;
        parenthesized!(inner in input);
        return Ok(inner.parse::<Expr>()?.into_token_stream());
    }
    Ok(input.parse::<Lit>()?.into_token_stream())
}
