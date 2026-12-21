//! Parse checked attributes once, before selecting a native or builder emitter.
use proc_macro2::TokenStream;
use quote::{ToTokens, quote, quote_spanned};
use sofi_types::htmx::{HxSwap, InvalidHxSwap};
use syn::{
    Error, Expr, Lit, LitStr, Result, Token, parenthesized,
    parse::{Parse, ParseStream},
    spanned::Spanned,
    token,
};

use crate::{attribute, schema::Kit};

const KNOWN: &[&str] = &[
    "hx-boost",
    "hx-confirm",
    "hx-delete",
    "hx-disable",
    "hx-disabled-elt",
    "hx-disinherit",
    "hx-encoding",
    "hx-ext",
    "hx-get",
    "hx-headers",
    "hx-history",
    "hx-history-elt",
    "hx-include",
    "hx-indicator",
    "hx-inherit",
    "hx-params",
    "hx-patch",
    "hx-post",
    "hx-preserve",
    "hx-prompt",
    "hx-push-url",
    "hx-put",
    "hx-replace-url",
    "hx-request",
    "hx-select",
    "hx-select-oob",
    "hx-sse",
    "hx-swap",
    "hx-swap-oob",
    "hx-sync",
    "hx-target",
    "hx-trigger",
    "hx-validate",
    "hx-vals",
    "hx-vars",
    "hx-ws",
];

#[derive(Debug, thiserror::Error)]
#[error("unknown {family} attribute `{name}`{hint}")]
struct UnknownAttribute<'a> {
    family: &'static str,
    name: &'a str,
    hint: String,
}

#[derive(Debug, thiserror::Error)]
#[error("invalid hx-swap value `{0}`; {1}")]
struct InvalidSwap(String, #[source] InvalidHxSwap);

fn is_event(key: &str) -> bool {
    key.strip_prefix("hx-on:")
        .or_else(|| key.strip_prefix("hx-on-"))
        .is_some_and(|event| !event.trim_start_matches([':', '-']).is_empty())
}

/// Ordinary attributes leave their value for the caller's own grammar.
pub(crate) fn attribute(
    kit: &Kit,
    input: ParseStream<'_>,
    tokens: &TokenStream,
    key: &str,
) -> Result<Option<Swap>> {
    match key {
        "hx-swap" => {
            input
                .parse::<Token![=]>()
                .map_err(|_| Error::new_spanned(tokens, "attribute `hx-swap` requires a value"))?;
            input.parse().map(Some)
        }
        name if has_prefix(name, "hx-") && !is_event(name) && !KNOWN.contains(&name) => {
            let hint = attribute::suggestion(name, KNOWN.iter().copied());
            Err(Error::new_spanned(tokens, UnknownAttribute { family: "htmx", name, hint }))
        }
        name if has_prefix(name, "data-") => check_data_attribute(kit, tokens, name).map(|()| None),
        _ => Ok(None),
    }
}

fn has_prefix(name: &str, prefix: &str) -> bool {
    name.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn check_data_attribute(kit: &Kit, tokens: &TokenStream, name: &str) -> Result<()> {
    match kit.data_names()? {
        Some(names) if !names.contains(name) => {
            let hint = attribute::suggestion(name, names.iter().map(String::as_str));
            Err(Error::new_spanned(tokens, UnknownAttribute { family: "data", name, hint }))
        }
        Some(_) | None => Ok(()),
    }
}

pub(crate) struct SwapLiteral(LitStr);

impl TryFrom<LitStr> for SwapLiteral {
    type Error = Error;

    fn try_from(literal: LitStr) -> Result<Self> {
        HxSwap::try_from(literal.value()).map_err(|source| invalid_swap(&literal, source))?;
        Ok(Self(literal))
    }
}

fn invalid_swap(literal: &LitStr, source: InvalidHxSwap) -> Error {
    Error::new(literal.span(), InvalidSwap(literal.value(), source))
}

impl Parse for SwapLiteral {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        input.parse::<LitStr>()?.try_into()
    }
}

impl ToTokens for SwapLiteral {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        self.0.to_tokens(tokens);
    }
}

pub(crate) enum Swap {
    Required(TokenStream),
    Optional(TokenStream),
}

impl Parse for Swap {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        match (input.peek(token::Bracket), input.peek(token::Paren)) {
            (true, _) => Ok(Self::optional(&attribute::bracket(input)?)),
            (_, true) => parenthesized_swap(input),
            _ => input.parse().map(Self::literal),
        }
    }
}

impl Swap {
    fn literal(value: SwapLiteral) -> Self {
        Self::Required(value.into_token_stream())
    }

    fn optional(expr: &Expr) -> Self {
        Self::Optional(quote_spanned! {expr.span()=> {
            let swap: ::core::option::Option<__SofiHxSwap> = #expr;
            swap
        } })
    }
}

fn parenthesized_swap(input: ParseStream<'_>) -> Result<Swap> {
    let inner;
    parenthesized!(inner in input);
    let expr = inner.parse::<Expr>()?;
    if let Expr::Lit(syn::ExprLit { lit: Lit::Str(literal), .. }) = expr {
        return literal.try_into().map(Swap::literal);
    }
    Ok(Swap::Required(quote_spanned! {expr.span()=> { let swap: __SofiHxSwap = #expr; swap } }))
}

impl ToTokens for Swap {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        match self {
            Self::Required(value) => quote! { = (#value) },
            Self::Optional(value) => quote! { = [#value] },
        }
        .to_tokens(tokens);
    }
}
