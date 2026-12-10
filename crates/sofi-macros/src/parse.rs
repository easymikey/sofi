//! Walk markup positions only; syn consumes Rust headers and match patterns.
use crate::lower;
use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote};
use std::collections::BTreeMap;
use syn::{
    Expr, Ident, LitStr, Pat, Path, Result, Stmt, Token, braced, bracketed, ext::IdentExt,
    parse::ParseStream, token,
};

pub(super) struct Element {
    pub(super) ty: Ident,
    pub(super) children: bool,
    pub(super) attrs: BTreeMap<String, (Ident, bool)>,
}
pub(super) struct Kit {
    pub(super) path: Path,
    pub(super) tags: BTreeMap<String, Element>,
}
fn sequence<T, C: FromIterator<T>>(
    input: ParseStream<'_>,
    mut next: impl FnMut() -> Result<T>,
) -> Result<C> {
    std::iter::from_fn(|| (!input.is_empty()).then(&mut next)).collect()
}
fn row(input: ParseStream<'_>) -> Result<(String, Element)> {
    let name = input.parse::<LitStr>()?.value();
    let ty = input.call(Ident::parse_any)?;
    let children = input.parse::<syn::LitBool>()?.value;
    let fields;
    braced!(fields in input);
    let attrs = sequence(&fields, || {
        Ok((
            fields.parse::<LitStr>()?.value(),
            (fields.call(Ident::parse_any)?, fields.parse::<syn::LitBool>()?.value),
        ))
    })?;
    Ok((name, Element { ty, children, attrs }))
}
pub(super) fn template(input: ParseStream<'_>) -> Result<TokenStream> {
    let path = input.parse()?;
    input.parse::<Token![;]>()?;
    let rows;
    bracketed!(rows in input);
    let tags = sequence(&rows, || row(&rows))?;
    let body = body(&Kit { path, tags }, input)?;
    Ok(quote! { ::maud::html! { #body } })
}
pub(super) fn body(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    sequence(input, || one(kit, input))
}
fn block(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    let inner;
    braced!(inner in input);
    let markup = body(kit, &inner)?;
    Ok(quote! { { #markup } })
}
fn one(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) {
        return directive(kit, input, true);
    }
    if input.peek(token::Brace) {
        return block(kit, input);
    }
    if input.peek(Ident::peek_any) {
        return named(kit, input);
    }
    if input.peek(Token![.]) || input.peek(Token![#]) {
        return native(kit, input, &TokenStream::new());
    }
    Ok(input.parse::<TokenTree>()?.into_token_stream())
}
fn named(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    let (tag, tokens) = lower::name(input)?;
    if tag.contains('-') {
        lower::element(kit, input, &tag, &tokens)
    } else {
        native(kit, input, &tokens)
    }
}
fn native(kit: &Kit, input: ParseStream<'_>, tag: &TokenStream) -> Result<TokenStream> {
    let attrs: TokenStream = std::iter::from_fn(|| {
        (!input.is_empty() && !input.peek(Token![;]) && !input.peek(token::Brace))
            .then(|| native_attr(kit, input))
    })
    .collect::<Result<_>>()?;
    let end = if input.peek(token::Brace) {
        block(kit, input)?
    } else {
        input.parse::<Option<Token![;]>>()?.into_token_stream()
    };
    Ok(quote! { #tag #attrs #end })
}
fn native_attr(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    // Groups and directive bodies in attribute values are not element positions.
    let value_follows = input.peek(Token![=]) || input.peek(Token![.]) || input.peek(Token![#]);
    let first = input.parse::<TokenTree>()?;
    if !value_follows || input.is_empty() {
        return Ok(first.into_token_stream());
    }
    let value = if input.peek(Token![@]) {
        directive(kit, input, false)?
    } else {
        input.parse::<TokenTree>()?.into_token_stream()
    };
    Ok(quote! { #first #value })
}
fn directive(kit: &Kit, input: ParseStream<'_>, rewrite: bool) -> Result<TokenStream> {
    let at = input.parse::<Token![@]>()?;
    if input.peek(Token![let]) {
        let stmt = input.parse::<Stmt>()?;
        return Ok(quote! { #at #stmt });
    }
    let otherwise = input.parse::<Option<Token![else]>>()?;
    let is_match = input.peek(Token![match]);
    let header = if otherwise.is_some() && !input.peek(Token![if]) {
        TokenStream::new()
    } else {
        header(input)?
    };
    let markup = if !rewrite {
        input.parse::<TokenTree>()?.into_token_stream()
    } else if is_match {
        match_body(kit, input)?
    } else {
        block(kit, input)?
    };
    let tail = if input.peek(Token![@]) && input.peek2(Token![else]) {
        directive(kit, input, rewrite)?
    } else {
        TokenStream::new()
    };
    Ok(quote! { #at #otherwise #header #markup #tail })
}
fn header(input: ParseStream<'_>) -> Result<TokenStream> {
    let kw = input.call(Ident::parse_any)?;
    let binding = if kw == "for" {
        let pat = Pat::parse_multi_with_leading_vert(input)?;
        let in_token = input.parse::<Token![in]>()?;
        quote! { #pat #in_token }
    } else {
        TokenStream::new()
    };
    let expr = Expr::parse_without_eager_brace(input)?;
    Ok(quote! { #kw #binding #expr })
}
fn match_body(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    let arms;
    braced!(arms in input);
    let markup: TokenStream = sequence(&arms, || arm(kit, &arms))?;
    Ok(quote! { { #markup } })
}
fn arm(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    let pat = Pat::parse_multi_with_leading_vert(input)?;
    let guard = if input.peek(Token![if]) {
        let kw = input.parse::<Token![if]>()?;
        let expr = input.parse::<Expr>()?;
        quote! { #kw #expr }
    } else {
        TokenStream::new()
    };
    let arrow = input.parse::<Token![=>]>()?;
    let markup = one(kit, input)?;
    let comma = input.parse::<Option<Token![,]>>()?;
    Ok(quote! { #pat #guard #arrow #markup #comma })
}
