//! Parse checked attributes once, before selecting a native or builder emitter.
use proc_macro2::TokenStream;
use quote::{ToTokens, quote, quote_spanned};
use sofi_types::htmx::values::InvalidValue;
use sofi_types::htmx::values::{Attribute, KNOWN};
use syn::{
    Error, Expr, Lit, LitStr, Result, Token, parenthesized,
    parse::{Parse, ParseStream},
    spanned::Spanned,
    token,
};

use crate::{
    attribute,
    schema::{HtmxChecking, Kit},
};

#[derive(Debug, thiserror::Error)]
#[error("unknown {family} attribute `{name}`{hint}")]
struct UnknownAttribute<'a> {
    family: &'static str,
    name: &'a str,
    hint: String,
}

#[derive(Debug, thiserror::Error)]
#[error("invalid {name} value `{value}`; {source}")]
struct InvalidLiteral<'a> {
    name: &'a str,
    value: String,
    source: InvalidValue,
}

fn unknown_attribute(tokens: &TokenStream, name: &str) -> Error {
    let key = name.to_ascii_lowercase();
    let hint = if key.starts_with("hx-on:") || key.starts_with("hx-on-") {
        "; expected an event name, e.g. `hx-on:click` or `hx-on::after-request`".to_owned()
    } else {
        attribute::suggestion(&key, KNOWN.iter().copied())
    };
    Error::new_spanned(tokens, UnknownAttribute { family: "htmx", name, hint })
}

// Only flag malformed prefixes when the entire remaining name is known.
// Do not shadow declared setters or local component props.
pub(crate) fn check_prefix(kit: &Kit, key: &str, tokens: &TokenStream) -> Result<()> {
    if kit.htmx == HtmxChecking::Lenient {
        return Ok(());
    }
    let Some(suffix) = key
        .strip_prefix("xh-")
        .or_else(|| key.strip_prefix("hx_"))
        .or_else(|| key.strip_prefix("hx").filter(|s| !s.starts_with('-')))
    else {
        return Ok(());
    };
    let Some(correct) =
        KNOWN.iter().find(|candidate| candidate.strip_prefix("hx-") == Some(suffix))
    else {
        return Ok(());
    };
    let hint = format!("; did you mean `{correct}`?");
    Err(Error::new_spanned(tokens, UnknownAttribute { family: "htmx", name: key, hint }))
}

pub(crate) fn attribute(
    kit: &Kit,
    input: ParseStream<'_>,
    tokens: &TokenStream,
    key: &str,
) -> Result<Option<Swap>> {
    if kit.htmx == HtmxChecking::Lenient {
        return Ok(None);
    }
    if attribute::has_prefix(key, "data-") {
        check_data_attribute(kit, tokens, key)?;
        return Ok(None);
    }
    if !attribute::has_prefix(key, "hx-") {
        return Ok(None);
    }
    let attr = Attribute::classify(key).ok_or_else(|| unknown_attribute(tokens, key))?;
    match attr {
        Attribute::Swap => {
            input
                .parse::<Token![=]>()
                .map_err(|_| Error::new_spanned(tokens, "attribute `hx-swap` requires a value"))?;
            return input.parse().map(Some);
        }
        Attribute::Boost | Attribute::Target | Attribute::Trigger | Attribute::Sync => {
            check_literal(input, key, attr)?;
        }
        Attribute::Other => {}
    }
    Ok(None)
}

// Inspect only a complete string literal. Leave flags, optional values and
// expressions (including `("...".method())`) for the original Maud grammar.
fn check_literal(input: ParseStream<'_>, key: &str, attr: Attribute) -> Result<()> {
    if !input.peek(Token![=]) {
        return Ok(());
    }
    let lookahead = input.fork();
    lookahead.parse::<Token![=]>()?;
    let inner;
    let grouped = lookahead.peek(token::Paren);
    let value = if grouped {
        parenthesized!(inner in lookahead);
        &inner
    } else {
        &lookahead
    };
    if !value.peek(LitStr) {
        return Ok(());
    }
    let literal = value.parse::<LitStr>()?;
    if grouped && !value.is_empty() {
        return Ok(());
    }
    validate_literal(key, attr, &literal)
}

fn validate_literal(name: &str, attr: Attribute, literal: &LitStr) -> Result<()> {
    let value = literal.value();
    attr.validate(&value)
        .map_err(|source| Error::new(literal.span(), InvalidLiteral { name, value, source }))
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
        validate_literal("hx-swap", Attribute::Swap, &literal)?;
        Ok(Self(literal))
    }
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
    Literal(TokenStream),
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
        Self::Literal(value.into_token_stream())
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
            Self::Literal(value) | Self::Required(value) => quote! { = (#value) },
            Self::Optional(value) => quote! { = [#value] },
        }
        .to_tokens(tokens);
    }
}
