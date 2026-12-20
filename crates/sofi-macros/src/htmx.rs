//! Experimental typed `hx-*` attributes: known names and `hx-swap` values.
use proc_macro2::TokenStream;
use syn::{Error, LitStr, Result, parse::ParseStream};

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

const SWAP_STYLES: &[&str] = &[
    "innerHTML",
    "outerHTML",
    "beforebegin",
    "afterbegin",
    "beforeend",
    "afterend",
    "delete",
    "none",
];

const SWAP_MODIFIERS: &[&str] =
    &["swap:", "settle:", "show:", "scroll:", "transition:", "ignoreTitle:", "focus-scroll:"];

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

/// Checks an `hx-*` attribute name and a literal `hx-swap` value. `input` is just past any `=`.
pub(crate) fn validate(
    input: ParseStream<'_>,
    tokens: &TokenStream,
    key: &str,
    has_value: bool,
) -> Result<()> {
    if !key.starts_with("hx-") {
        return Ok(());
    }
    if !known(key) {
        let hint = did_you_mean(key);
        return Err(Error::new_spanned(tokens, format!("unknown htmx attribute `{key}`{hint}")));
    }
    if key == "hx-swap" && has_value && input.peek(LitStr) {
        return swap(&input.fork().parse::<LitStr>()?);
    }
    Ok(())
}

fn swap(literal: &LitStr) -> Result<()> {
    let value = literal.value();
    let mut words = value.split_whitespace();
    let first = words.next().unwrap_or_default();
    let styled = SWAP_STYLES.contains(&first);
    let rest: Vec<&str> = if styled { words.collect() } else { value.split_whitespace().collect() };
    match rest.iter().find(|word| !modifier(word)) {
        None if styled || !rest.is_empty() => Ok(()),
        _ => Err(Error::new_spanned(
            literal,
            format!(
                "invalid hx-swap value `{value}`; use one of {} with optional modifiers ({})",
                SWAP_STYLES.join(", "),
                SWAP_MODIFIERS.join(", "),
            ),
        )),
    }
}

fn modifier(word: &str) -> bool {
    SWAP_MODIFIERS
        .iter()
        .any(|prefix| word.strip_prefix(prefix).is_some_and(|tail| !tail.is_empty()))
}
