//! Walk markup positions only; syn consumes Rust headers and match patterns.
use crate::lower;
use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote};
use std::collections::BTreeMap;
use syn::{
    Expr, Ident, Lit, LitStr, Pat, Path, Result, Stmt, Token, braced, bracketed, ext::IdentExt,
    parenthesized, parse::ParseStream, token,
};

#[derive(Clone)]
pub(super) struct Attr {
    pub(super) method: Ident,
    pub(super) flag: bool,
}

pub(super) struct Element {
    pub(super) ty: Ident,
    pub(super) children: bool,
    pub(super) attrs: Attributes,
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
type Attributes = BTreeMap<String, Attr>;
fn attributes(input: ParseStream<'_>) -> Result<Attributes> {
    let fields;
    braced!(fields in input);
    sequence(&fields, || {
        Ok((
            fields.parse::<LitStr>()?.value(),
            Attr {
                method: fields.call(Ident::parse_any)?,
                flag: fields.parse::<syn::LitBool>()?.value,
            },
        ))
    })
}
fn row(input: ParseStream<'_>, globals: &Attributes) -> Result<(String, Element)> {
    let name = input.parse::<LitStr>()?.value();
    let ty = input.call(Ident::parse_any)?;
    let children = input.parse::<syn::LitBool>()?.value;
    let excluded;
    bracketed!(excluded in input);
    let excluded: Vec<_> = sequence(&excluded, || excluded.parse::<LitStr>().map(|s| s.value()))?;
    let attrs = globals
        .iter()
        .filter(|(k, _)| !excluded.contains(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .chain(attributes(input)?)
        .collect();
    Ok((name, Element { ty, children, attrs }))
}
pub(super) fn template(input: ParseStream<'_>) -> Result<TokenStream> {
    let path = input.parse()?;
    input.parse::<Token![;]>()?;
    let rows;
    bracketed!(rows in input);
    let globals = attributes(&rows)?;
    rows.parse::<Token![;]>()?;
    let tags = sequence(&rows, || row(&rows, &globals))?;
    let body = body(&Kit { path, tags }, input)?;
    Ok(quote! { ::maud::html! { #body } })
}
pub(super) fn body(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    sequence(input, || one(Context::Markup(kit), input))
}

#[derive(Clone, Copy)]
enum Context<'a> {
    Markup(&'a Kit),
    NativeAttribute,
    BuilderAttribute(&'a Ident),
}

fn block(context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let inner;
    braced!(inner in input);
    let markup: TokenStream = sequence(&inner, || one(context, &inner))?;
    Ok(quote! { { #markup } })
}
fn one(context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) {
        return directive(context, input);
    }
    if !matches!(context, Context::NativeAttribute) && input.peek(token::Brace) {
        return block(context, input);
    }
    match context {
        Context::Markup(kit) => markup(kit, input),
        Context::BuilderAttribute(buf) => attr_value(buf, input),
        Context::NativeAttribute => Ok(input.parse::<TokenTree>()?.into_token_stream()),
    }
}
fn markup(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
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
            .then(|| native_attr(input))
    })
    .collect::<Result<_>>()?;
    let end = if input.peek(token::Brace) {
        block(Context::Markup(kit), input)?
    } else {
        input.parse::<Option<Token![;]>>()?.into_token_stream()
    };
    Ok(quote! { #tag #attrs #end })
}
fn native_attr(input: ParseStream<'_>) -> Result<TokenStream> {
    // Groups and directive bodies in attribute values are not element positions.
    let value_follows = input.peek(Token![=]) || input.peek(Token![.]) || input.peek(Token![#]);
    let first = input.parse::<TokenTree>()?;
    if !value_follows || input.is_empty() {
        return Ok(first.into_token_stream());
    }
    let value = one(Context::NativeAttribute, input)?;
    Ok(quote! { #first #value })
}
fn directive(context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let at = input.parse::<Token![@]>()?;
    // Native Maud keeps `@`; builder values lower to ordinary Rust statements.
    let at = (!matches!(context, Context::BuilderAttribute(_))).then_some(at);
    if input.peek(Token![let]) {
        let stmt = input.parse::<Stmt>()?;
        return Ok(quote! { #at #stmt });
    }
    let otherwise = input.parse::<Option<Token![else]>>()?;
    let is_match = input.peek(Token![match]);
    let header =
        (otherwise.is_none() || input.peek(Token![if])).then(|| header(input)).transpose()?;
    let body = if matches!(context, Context::NativeAttribute) {
        input.parse::<TokenTree>()?.into_token_stream()
    } else if is_match {
        match_body(context, input)?
    } else {
        block(context, input)?
    };
    let tail = (input.peek(Token![@]) && input.peek2(Token![else]))
        .then(|| directive(context, input))
        .transpose()?;
    Ok(quote! { #at #otherwise #header #body #tail })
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
fn match_body(context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let arms;
    braced!(arms in input);
    let markup: TokenStream = sequence(&arms, || arm(context, &arms))?;
    Ok(quote! { { #markup } })
}
fn arm(context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let pat = Pat::parse_multi_with_leading_vert(input)?;
    let guard = if input.peek(Token![if]) {
        let kw = input.parse::<Token![if]>()?;
        let expr = input.parse::<Expr>()?;
        quote! { #kw #expr }
    } else {
        TokenStream::new()
    };
    let arrow = input.parse::<Token![=>]>()?;
    let body = one(context, input)?;
    let body = if matches!(context, Context::BuilderAttribute(_)) {
        quote! { { #body } }
    } else {
        body
    };
    let comma = input.parse::<Option<Token![,]>>()?;
    Ok(quote! { #pat #guard #arrow #body #comma })
}
pub(super) fn attr_directive(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) && input.peek2(Token![let]) {
        return Err(input.error("`@let` is not an attribute value expression"));
    }
    directive(Context::BuilderAttribute(buf), input)
}
fn write_fmt(buf: &Ident, value: impl ToTokens) -> TokenStream {
    quote! {
        let _ = ::core::fmt::Write::write_fmt(&mut #buf, ::core::format_args!("{}", #value));
    }
}
fn attr_value(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(token::Paren) {
        let inner;
        parenthesized!(inner in input);
        return Ok(write_fmt(buf, inner.parse::<Expr>()?));
    }
    if input.peek(LitStr) {
        let s: LitStr = input.parse()?;
        return Ok(quote! { #buf.push_str(#s); });
    }
    if input.peek(Lit) {
        return Ok(write_fmt(buf, input.parse::<Lit>()?));
    }
    Err(input.error("expected literal, `(expr)`, `{ ... }`, or `@` directive in attribute value"))
}
