//! Experimental typed `hx-*` attributes: known names and `hx-swap` values.
use proc_macro2::TokenStream;
use quote::quote_spanned;
use sofi_types::htmx::HxSwap;
use syn::{Error, LitStr, Result, parse::ParseStream, spanned::Spanned, token};

/// htmx 2 attributes. `hx-on…` handlers are checked by prefix.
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

fn known(key: &str) -> bool {
    KNOWN.contains(&key) || key.starts_with("hx-on")
}

fn did_you_mean(key: &str) -> String {
    KNOWN
        .iter()
        .map(|candidate| (strsim::osa_distance(key, candidate), candidate))
        .filter(|(distance, _)| *distance <= 2)
        .min()
        .map(|(_, closest)| format!("; did you mean `{closest}`?"))
        .unwrap_or_default()
}

/// Checks an `hx-*` attribute name and requires a value for `hx-swap`.
pub(crate) fn validate(tokens: &TokenStream, key: &str, has_value: bool) -> Result<()> {
    if !key.starts_with("hx-") {
        return Ok(());
    }
    if !known(key) {
        let hint = did_you_mean(key);
        return Err(Error::new_spanned(tokens, format!("unknown htmx attribute `{key}`{hint}")));
    }
    if key == "hx-swap" && !has_value {
        return Err(Error::new_spanned(tokens, "attribute `hx-swap` requires a value"));
    }
    Ok(())
}

/// Returns optionality and a Rust expression for the value following `=`.
pub(crate) fn swap_value(input: ParseStream<'_>) -> Result<(bool, TokenStream)> {
    if input.peek(token::Bracket) {
        let expr = crate::lower::bracket(input)?;
        let span = expr.span();
        return Ok((
            true,
            quote_spanned! {span=> {
                let swap: ::core::option::Option<__SofiHxSwap> = #expr;
                swap
            } },
        ));
    }
    let expr = crate::lower::value(input)?;
    if let Ok(literal) = syn::parse2::<LitStr>(expr.clone()) {
        validate_literal(&literal)?;
        return Ok((false, expr));
    }
    let span = expr.span();
    Ok((false, quote_spanned! {span=> { let swap: __SofiHxSwap = #expr; swap } }))
}

pub(super) fn validate_literal(literal: &LitStr) -> Result<()> {
    let value = literal.value();
    HxSwap::try_from(value.as_str()).map_err(|error| {
        Error::new_spanned(literal, format!("invalid hx-swap value `{value}`; {error}"))
    })?;
    Ok(())
}

pub(crate) fn swap_setter(
    input: ParseStream<'_>,
    tokens: &TokenStream,
    optional_setter: &str,
) -> Result<TokenStream> {
    let (optional, value) = swap_value(input)?;
    let method = if optional { optional_setter } else { "attr" };
    let setter = syn::Ident::new(method, tokens.span());
    Ok(quote_spanned! {tokens.span()=> .#setter("hx-swap", #value) })
}
