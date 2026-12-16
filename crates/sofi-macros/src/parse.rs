//! Walk markup positions only; syn consumes Rust headers and match patterns.
use crate::lower;
use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote};
use std::collections::{BTreeMap, BTreeSet};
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
    attrs: Attributes,
    excluded: BTreeSet<String>,
}
impl Element {
    pub(super) fn setter<'a>(&'a self, kit: &'a Kit, key: &str) -> Option<&'a Attr> {
        self.attrs
            .get(key)
            .or_else(|| kit.globals.get(key).filter(|_| !self.excluded.contains(key)))
    }

    pub(super) fn names<'a>(&'a self, kit: &'a Kit) -> impl Iterator<Item = &'a String> {
        self.attrs.keys().chain(
            kit.globals
                .keys()
                .filter(|name| !self.excluded.contains(*name) && !self.attrs.contains_key(*name)),
        )
    }
}
pub(super) struct Kit {
    pub(super) path: Path,
    globals: Attributes,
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
fn row(input: ParseStream<'_>) -> Result<(String, Element)> {
    let name = input.parse::<LitStr>()?.value();
    let ty = input.call(Ident::parse_any)?;
    let children = input.parse::<syn::LitBool>()?.value;
    let excluded;
    bracketed!(excluded in input);
    let excluded = sequence(&excluded, || excluded.parse::<LitStr>().map(|s| s.value()))?;
    let attrs = attributes(input)?;
    Ok((name, Element { ty, children, attrs, excluded }))
}
pub(super) fn template(input: ParseStream<'_>) -> Result<TokenStream> {
    let path = input.parse()?;
    input.parse::<Token![;]>()?;
    let rows;
    bracketed!(rows in input);
    let globals = attributes(&rows)?;
    rows.parse::<Token![;]>()?;
    let tags = sequence(&rows, || row(&rows))?;
    let body = body(&Kit { path, globals, tags }, input)?;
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
    let at = marker(context, input)?;
    if input.peek(Token![let]) {
        let stmt = input.parse::<Stmt>()?;
        return Ok(quote! { #at #stmt });
    }
    let mut tokens = branch(context, input, at)?;
    while input.peek(Token![@]) && input.peek2(Token![else]) {
        let next = marker(context, input)?;
        branch(context, input, next)?.to_tokens(&mut tokens);
    }
    Ok(tokens)
}
fn marker(context: Context<'_>, input: ParseStream<'_>) -> Result<Option<Token![@]>> {
    let at = input.parse::<Token![@]>()?;
    // Native Maud keeps `@`; builder values lower to ordinary Rust statements.
    Ok(match context {
        Context::Markup(_) | Context::NativeAttribute => Some(at),
        Context::BuilderAttribute(_) => None,
    })
}
fn branch(
    context: Context<'_>,
    input: ParseStream<'_>,
    at: Option<Token![@]>,
) -> Result<TokenStream> {
    let otherwise = input.parse::<Option<Token![else]>>()?;
    let is_match = input.peek(Token![match]);
    let header =
        (otherwise.is_none() || input.peek(Token![if])).then(|| header(input)).transpose()?;
    let body = match context {
        Context::NativeAttribute => input.parse::<TokenTree>()?.into_token_stream(),
        Context::Markup(_) | Context::BuilderAttribute(_) if is_match => {
            match_body(context, input)?
        }
        Context::Markup(_) | Context::BuilderAttribute(_) => block(context, input)?,
    };
    Ok(quote! { #at #otherwise #header #body })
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

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse::Parser;

    #[test]
    fn local_setters_override_exclusions_without_affecting_other_tags() {
        let lowered = template
            .parse2(quote! {
                kit; [{ "hidden" global true "title" title false };
                    "x-first" First false ["hidden"] { "hidden" local true }
                    "x-next" Next false [] {}
                ]
                x-first hidden; x-next hidden;
            })
            .unwrap();
        let expected = quote! { ::maud::html! {
            ({ use kit::__SofiElement as _; kit::First::new().local(true) })
            ({ use kit::__SofiElement as _; kit::Next::new().global(true) })
        } };
        assert_eq!(lowered.to_string(), expected.to_string());
    }

    #[test]
    fn else_chains_keep_native_markers_and_stop_before_the_next_directive() {
        let markup = quote! {
            div title=@if a { "A" } @else if b { "B" } @else { "C" };
            @if a { "D" } @else { "E" } @let f = 1;
        };
        let lowered = template.parse2(quote! { kit; [{};] #markup }).unwrap();
        assert_eq!(lowered.to_string(), quote! { ::maud::html! { #markup } }.to_string());
    }

    #[test]
    fn hints_count_unicode_characters_instead_of_bytes() {
        let error = template
            .parse2(quote! {
                kit; [{}; "x-世界" First true [] {}]
                x-ab;
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "unknown custom element `x-ab`; did you mean `x-世界`?");
    }

    #[test]
    fn hints_skip_excluded_globals_and_break_ties_by_name() {
        let error = template
            .parse2(quote! {
                kit; [{ "abc" first true "abb" second true };
                    "x-tag" Tag false ["abc"] { "abd" local true }
                ]
                x-tag abc;
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "unknown attribute `abc` on `x-tag`; did you mean `abb`?");
    }
}
