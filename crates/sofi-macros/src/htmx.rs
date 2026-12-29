//! Parse checked attributes once, before selecting a native or builder emitter.
use proc_macro2::TokenStream;
use quote::{ToTokens, quote, quote_spanned};
use sofi_types::htmx::values::{Attribute, KNOWN, split_top_level_commas};
use syn::{
    Error, Expr, LitStr, Result, Token, parenthesized,
    parse::{Parse, ParseStream},
    spanned::Spanned,
    token,
};

use crate::{
    attribute,
    schema::{HtmxChecking, Kit, Names},
};

type Events<'a> = Option<(&'a str, &'a Names)>;

fn unknown_attribute(tokens: &TokenStream, name: &str) -> Error {
    let key = name.to_ascii_lowercase();
    let hint = if key.starts_with("hx-on:") || key.starts_with("hx-on-") {
        "; expected an event name, e.g. `hx-on:click` or `hx-on::after-request`".to_owned()
    } else {
        attribute::suggestion(&key, KNOWN.iter().copied())
    };
    Error::new_spanned(tokens, format_args!("unknown htmx attribute `{name}`{hint}"))
}

// Only flag malformed prefixes when the entire remaining name is known.
// Do not shadow declared setters or local component props.
pub(crate) fn check_prefix(kit: &Kit<'_>, key: &str, tokens: &TokenStream) -> Result<()> {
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
    Err(Error::new_spanned(
        tokens,
        format_args!("unknown htmx attribute `{key}`; did you mean `{correct}`?"),
    ))
}

pub(crate) fn attribute(
    kit: &Kit<'_>,
    input: ParseStream<'_>,
    name: &attribute::Name,
    events: Events<'_>,
) -> Result<Option<Swap>> {
    if kit.htmx == HtmxChecking::Lenient {
        return Ok(None);
    }
    let attribute::Name { tokens, text: key } = name;
    if attribute::has_prefix(key, "data-") {
        check_data_attribute(kit, tokens, key)?;
        return Ok(None);
    }
    if key.eq_ignore_ascii_case("sse-connect") || key.eq_ignore_ascii_case("sse-swap") {
        check_sse(name, input)?;
        return Ok(None);
    }
    if !attribute::has_prefix(key, "hx-") {
        return Ok(None);
    }
    let attr = Attribute::classify(key).ok_or_else(|| unknown_attribute(tokens, key))?;
    if attr == Attribute::Swap {
        input
            .parse::<Token![=]>()
            .map_err(|_| Error::new_spanned(tokens, "attribute `hx-swap` requires a value"))?;
        return input.parse().map(Some);
    }
    if let Some(literal) = literal(input)? {
        check_literal(key, attr, &literal, events)?;
    }
    Ok(None)
}

// Inspect only a complete string literal. Leave flags, optional values and
// expressions (including `("...".method())`) for the original Maud grammar.
fn literal(input: ParseStream<'_>) -> Result<Option<LitStr>> {
    if !input.peek(Token![=]) {
        return Ok(None);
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
        return Ok(None);
    }
    let literal = value.parse::<LitStr>()?;
    if grouped && !value.is_empty() {
        return Ok(None);
    }
    Ok(Some(literal))
}

fn check_literal(key: &str, attr: Attribute, literal: &LitStr, events: Events<'_>) -> Result<()> {
    let value = validate_literal(key, attr, literal)?;
    let selector = attr == Attribute::Target
        || key.eq_ignore_ascii_case("hx-indicator")
        || key.eq_ignore_ascii_case("hx-include");
    if selector && split_top_level_commas(&value).any(invalid_selector) {
        return Err(Error::new(
            literal.span(),
            format!(
                "invalid {key} value `{value}`; expected a selector, e.g. `#panel` or `closest form`"
            ),
        ));
    }
    if attr == Attribute::Trigger && events.is_some() {
        return split_top_level_commas(&value)
            .try_for_each(|trigger| check_trigger(trigger, events, literal));
    }
    Ok(())
}

fn check_trigger(trigger: &str, events: Events<'_>, literal: &LitStr) -> Result<()> {
    let event =
        trigger.split(|ch: char| ch == '[' || ch.is_whitespace()).next().unwrap_or_default();
    if built_in(event) || trigger.split_whitespace().any(|word| word.starts_with("from:")) {
        return Ok(());
    }
    check_event(events, literal, event)
}

fn invalid_selector(mut selector: &str) -> bool {
    while let Some(("global" | "closest" | "find" | "next" | "previous", rest)) =
        selector.split_once(char::is_whitespace)
    {
        selector = rest.trim_start();
    }
    matches!(selector, "" | "global" | "closest" | "find")
        || selector.strip_prefix(['#', '.']).is_some_and(|rest| {
            rest.is_empty() || rest.starts_with(['#', '.']) || rest.starts_with(char::is_whitespace)
        })
}

fn check_sse(name: &attribute::Name, input: ParseStream<'_>) -> Result<()> {
    let attribute::Name { tokens, text: key } = name;
    if !input.peek(Token![=]) {
        return Err(Error::new_spanned(tokens, format!("attribute `{key}` requires a value")));
    }
    let Some(literal) = literal(input)? else { return Ok(()) };
    let value = literal.value();
    if key.eq_ignore_ascii_case("sse-connect") {
        let error = "invalid sse-connect value; expected an event stream URL";
        return valid_endpoint(&value)
            .then_some(())
            .ok_or_else(|| Error::new(literal.span(), error));
    }
    // The server names these events independently of the element's DOM events.
    let mut names = value.split(',').map(str::trim);
    if value.chars().any(char::is_control)
        || names.any(|s| s.is_empty() || s.contains(char::is_whitespace))
    {
        return Err(Error::new(
            literal.span(),
            "invalid sse-swap value; expected a comma-separated list of event names",
        ));
    }
    Ok(())
}

fn valid_endpoint(value: &str) -> bool {
    if value.is_empty() || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let prefix = value.split(['/', '?', '#']).next().unwrap_or_default();
    if !prefix.contains(':') {
        return !value.starts_with('#');
    }
    let Some((scheme, rest)) = value.split_once("://") else { return false };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !rest.is_empty()
        && !rest.starts_with(['/', '?', '#'])
}

fn check_event(events: Events<'_>, literal: &LitStr, event: &str) -> Result<()> {
    let Some((tag, names)) = events else { return Ok(()) };
    if names.is_empty() || names.contains(event) {
        return Ok(());
    }
    let hint = attribute::suggestion(event, names.iter().map(String::as_str));
    Err(Error::new(literal.span(), format!("unknown event `{event}` on `{tag}`{hint}")))
}

fn built_in(event: &str) -> bool {
    const EVENTS: &str = "every load revealed intersect abort animationcancel animationend \
        animationiteration animationstart auxclick beforeinput beforematch beforetoggle blur cancel \
        change click close command compositionend compositionstart compositionupdate contextmenu \
        copy cut dblclick drag dragend dragenter dragleave dragover dragstart drop error focus \
        focusin focusout formdata gotpointercapture input invalid keydown keypress keyup \
        lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup \
        paste pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover \
        pointerup reset resize scroll scrollend search select selectionchange selectstart slotchange \
        submit toggle touchcancel touchend touchmove touchstart transitioncancel transitionend \
        transitionrun transitionstart wheel";
    event.starts_with("htmx:")
        || event.starts_with("sse:")
        || EVENTS.split_ascii_whitespace().any(|name| name == event)
}

fn validate_literal(name: &str, attr: Attribute, literal: &LitStr) -> Result<String> {
    let value = literal.value();
    attr.validate(&value).map_err(|source| {
        Error::new(literal.span(), format_args!("invalid {name} value `{value}`; {source}"))
    })?;
    Ok(value)
}

fn check_data_attribute(kit: &Kit<'_>, tokens: &TokenStream, name: &str) -> Result<()> {
    match kit.data_names()? {
        Some(names) if !names.contains(name) => {
            let hint = attribute::suggestion(name, names.iter().map(String::as_str));
            Err(Error::new_spanned(tokens, format_args!("unknown data attribute `{name}`{hint}")))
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
        Self::Optional(quote_spanned! {expr.span()=>
            ::core::convert::identity::<::core::option::Option<__SofiHxSwap>>(#expr)
        })
    }
}

fn parenthesized_swap(input: ParseStream<'_>) -> Result<Swap> {
    let expr = attribute::expression(input)?;
    if let Ok(literal) = syn::parse2::<LitStr>(expr.clone()) {
        return literal.try_into().map(Swap::literal);
    }
    Ok(Swap::Required(
        quote_spanned! {expr.span()=> ::core::convert::identity::<__SofiHxSwap>(#expr) },
    ))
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
