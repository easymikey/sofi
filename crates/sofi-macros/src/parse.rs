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
    let ArmHead { pat, guard, arrow } = arm_head(input)?;
    let markup = one(kit, input)?;
    let comma = input.parse::<Option<Token![,]>>()?;
    Ok(quote! { #pat #guard #arrow #markup #comma })
}
struct ArmHead {
    pat: Pat,
    guard: TokenStream,
    arrow: Token![=>],
}
fn arm_head(input: ParseStream<'_>) -> Result<ArmHead> {
    let pat = Pat::parse_multi_with_leading_vert(input)?;
    let guard = if input.peek(Token![if]) {
        let kw = input.parse::<Token![if]>()?;
        let expr = input.parse::<Expr>()?;
        quote! { #kw #expr }
    } else {
        TokenStream::new()
    };
    let arrow = input.parse::<Token![=>]>()?;
    Ok(ArmHead { pat, guard, arrow })
}
pub(super) fn attr_directive(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) && input.peek2(Token![let]) {
        return Err(input.error("`@let` is not an attribute value expression"));
    }
    attr_directive_stmt(buf, input)
}
fn attr_directive_stmt(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    let _at = input.parse::<Token![@]>()?;
    if input.peek(Token![let]) {
        return Ok(input.parse::<Stmt>()?.into_token_stream());
    }
    let otherwise = input.parse::<Option<Token![else]>>()?;
    let is_match = input.peek(Token![match]);
    let header =
        (otherwise.is_none() || input.peek(Token![if])).then(|| header(input)).transpose()?;
    let body = if is_match { attr_match_body(buf, input)? } else { attr_block(buf, input)? };
    let tail = (input.peek(Token![@]) && input.peek2(Token![else]))
        .then(|| attr_directive_stmt(buf, input))
        .transpose()?;
    Ok(quote! { #otherwise #header #body #tail })
}
fn attr_block(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    let inner;
    braced!(inner in input);
    let stmts: TokenStream = sequence(&inner, || attr_one(buf, &inner))?;
    Ok(quote! { { #stmts } })
}
fn attr_match_body(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    let arms;
    braced!(arms in input);
    let body: TokenStream = sequence(&arms, || attr_arm(buf, &arms))?;
    Ok(quote! { { #body } })
}
fn attr_arm(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    let ArmHead { pat, guard, arrow } = arm_head(input)?;
    let body = attr_one(buf, input)?;
    let comma = input.parse::<Option<Token![,]>>()?;
    Ok(quote! { #pat #guard #arrow { #body } #comma })
}
fn write_fmt(buf: &Ident, value: impl ToTokens) -> TokenStream {
    quote! {
        let _ = ::core::fmt::Write::write_fmt(&mut #buf, ::core::format_args!("{}", #value));
    }
}
fn attr_one(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) {
        return attr_directive_stmt(buf, input);
    }
    if input.peek(token::Brace) {
        return attr_block(buf, input);
    }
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
