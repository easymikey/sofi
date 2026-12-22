//! Shared Maud name grammar and builder attribute lowering.
use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{ToTokens, quote, quote_spanned};
use syn::{
    Error, Expr, Ident, Lit, LitInt, LitStr, Result, Token, bracketed,
    ext::IdentExt,
    parenthesized,
    parse::{Parse, ParseStream},
    spanned::Spanned,
    token,
};

#[cfg(feature = "experimental-htmx")]
use crate::htmx;
#[cfg(feature = "experimental-components")]
use crate::local;
use crate::{
    lower::Target,
    parse,
    schema::{self, Kit, ParentSlots, Setter},
};

pub(crate) struct Name {
    pub text: String,
    pub tokens: TokenStream,
}

impl Parse for Name {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let tokens = name_tokens(input)?;
        let text = tokens.clone().into_iter().map(spelling).collect();
        Ok(Self { text, tokens })
    }
}

fn name_tokens(input: ParseStream<'_>) -> Result<TokenStream> {
    if !starts_fragment(input) {
        return Err(input.error("expected a Maud name"));
    }
    let first = input.parse::<TokenTree>()?;
    let tail = std::iter::from_fn(|| {
        (input.peek(Token![-]) || input.peek(Token![:])).then(|| name_tail(input))
    })
    .collect::<Result<TokenStream>>()?;
    Ok(quote! { #first #tail })
}
fn spelling(token: TokenTree) -> String {
    let TokenTree::Literal(literal) = token else { return token.to_string() };
    syn::parse2::<LitStr>(literal.to_token_stream())
        .map(|s| s.value())
        .unwrap_or_else(|_| literal.to_string())
}
fn starts_fragment(input: ParseStream<'_>) -> bool {
    input.peek(Ident::peek_any) || input.peek(LitStr) || input.peek(LitInt)
}
fn name_tail(input: ParseStream<'_>) -> Result<TokenStream> {
    let sep = if input.peek(Token![::]) {
        input.parse::<Token![::]>()?.into_token_stream()
    } else {
        input.parse::<TokenTree>()?.into_token_stream()
    };
    let part = starts_fragment(input).then(|| input.parse::<TokenTree>()).transpose()?;
    Ok(quote! { #sep #part })
}
pub(crate) fn bracket(input: ParseStream<'_>) -> Result<Expr> {
    let inner;
    bracketed!(inner in input);
    inner.parse()
}

fn is_global(key: &str) -> bool {
    matches!(key, "id" | "class" | "style" | "role" | "slot")
}
fn allows_raw(key: &str) -> bool {
    is_global(key)
        || ["data-", "aria-", "hx-"].iter().any(|prefix| key.starts_with(prefix))
        || key
            .strip_prefix("on")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase()))
}

pub(crate) fn suggestion<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> String {
    const LIMIT: usize = 2;
    let length = name.chars().count();
    candidates
        .filter(|candidate| length.abs_diff(candidate.chars().count()) <= LIMIT)
        .map(|candidate| (strsim::osa_distance(name, candidate), candidate))
        .filter(|(distance, _)| *distance <= LIMIT)
        .min()
        .map(|(_, closest)| format!("; did you mean `{closest}`?"))
        .unwrap_or_default()
}

enum Shorthand {
    Id,
    Class,
    ClassIf(TokenStream),
}

struct ShortAttribute {
    name: Name,
    kind: Shorthand,
}

impl Parse for ShortAttribute {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let id = input.parse::<Option<Token![#]>>()?;
        match id {
            Some(_) => Ok(Self { name: input.parse()?, kind: Shorthand::Id }),
            None => parse_class(input),
        }
    }
}

fn parse_class(input: ParseStream<'_>) -> Result<ShortAttribute> {
    input.parse::<Token![.]>()?;
    let name = input.parse()?;
    let kind = if input.peek(token::Bracket) {
        Shorthand::ClassIf(bracket(input)?.into_token_stream())
    } else {
        Shorthand::Class
    };
    Ok(ShortAttribute { name, kind })
}

fn shorthand(target: &Target<'_>, attr: ShortAttribute) -> TokenStream {
    let Name { text, tokens } = attr.name;
    let span = tokens.span();
    match (target, attr.kind) {
        (Target::Generated { .. }, Shorthand::Id) => quote_spanned! {span=> .attr("id", #text) },
        (Target::Generated { .. }, Shorthand::Class) => quote_spanned! {span=> .add_class(#text) },
        (Target::Generated { .. }, Shorthand::ClassIf(flag)) => {
            quote_spanned! {span=> .add_class(::core::convert::identity::<::core::primitive::bool>(#flag).then_some(#text)) }
        }
        #[cfg(feature = "experimental-components")]
        (Target::Local(_), Shorthand::Id) => quote_spanned! {span=> .id(#text) },
        #[cfg(feature = "experimental-components")]
        (Target::Local(_), Shorthand::Class) => quote_spanned! {span=> .class(#text) },
        #[cfg(feature = "experimental-components")]
        (Target::Local(_), Shorthand::ClassIf(flag)) => {
            quote_spanned! {span=> .class_if(#text, #flag) }
        }
    }
}

struct NamedAttribute<'a> {
    key: &'a str,
    tokens: &'a TokenStream,
    assigned: bool,
}

pub(crate) fn check_slot(parent: Option<ParentSlots<'_>>, literal: &LitStr) -> Result<()> {
    let Some(parent) = parent else { return Ok(()) };
    if parent.names.is_empty() {
        return Ok(());
    }
    let slot = literal.value();
    if parent.names.contains(&slot) {
        return Ok(());
    }
    let hint = suggestion(&slot, parent.names.iter().map(String::as_str));
    let valid = parent.names.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ");
    Err(Error::new(
        literal.span(),
        format!("unknown slot `{slot}` on `{}`{hint} (valid slots: {valid})", parent.tag),
    ))
}

pub(crate) fn lower(
    target: &Target<'_>,
    parent: Option<ParentSlots<'_>>,
    kit: &Kit,
    input: ParseStream<'_>,
) -> Result<TokenStream> {
    if input.peek(Token![.]) || input.peek(Token![#]) {
        return input.parse().map(|attr| shorthand(target, attr));
    }
    let Name { text: key, tokens } = input.parse()?;
    #[cfg(feature = "experimental-htmx")]
    if let Some(swap) = htmx::attribute(kit, input, &tokens, &key)? {
        return Ok(emit_raw(target, tokens.span(), &key, swap.into()));
    }
    #[cfg(not(feature = "experimental-htmx"))]
    let _: &Kit = kit;
    let attr = NamedAttribute {
        key: &key,
        tokens: &tokens,
        assigned: input.parse::<Option<Token![=]>>()?.is_some(),
    };
    match target {
        Target::Generated { tag, schema } => {
            let setter = resolve_setter(input, &attr, tag, schema)?;
            setter
                .map(|method| typed_setter(input, method, &attr, parent))
                .unwrap_or_else(|| raw_attribute(target, input, &attr, parent))
        }
        #[cfg(feature = "experimental-components")]
        Target::Local(_) if !allows_raw(&key) || matches!(key.as_str(), "id" | "class") => {
            local::prop_setter(input, &key, tokens.span(), attr.assigned)
        }
        #[cfg(feature = "experimental-components")]
        Target::Local(_) => raw_attribute(target, input, &attr, parent),
    }
}

fn resolve_setter<'a>(
    input: ParseStream<'_>,
    attr: &NamedAttribute<'_>,
    tag: &str,
    schema: &'a schema::Element<'_>,
) -> Result<Option<&'a Setter>> {
    if !attr.assigned && input.peek(Token![?]) && input.peek2(token::Bracket) {
        input.parse::<Token![?]>()?;
    }
    let key = attr.key;
    match schema.setter(key) {
        Some(setter) => Ok(Some(setter)),
        None if allows_raw(key) => Ok(None),
        None => {
            let hint = suggestion(key, schema.names());
            Err(Error::new_spanned(
                attr.tokens,
                format!("unknown attribute `{key}` on `{tag}`{hint}"),
            ))
        }
    }
}

fn raw_attribute(
    target: &Target<'_>,
    input: ParseStream<'_>,
    attr: &NamedAttribute<'_>,
    parent: Option<ParentSlots<'_>>,
) -> Result<TokenStream> {
    let NamedAttribute { key, tokens, assigned } = *attr;
    if !sofi_types::element::is_attribute_name(key) {
        return Err(Error::new_spanned(tokens, format!("invalid raw attribute name `{key}`")));
    }
    if !assigned && is_global(key) && matches!(target, Target::Generated { .. }) {
        return Err(Error::new_spanned(tokens, format!("attribute `{key}` requires a value")));
    }
    Ok(emit_raw(target, tokens.span(), key, RawValue::parse(input, assigned, key, parent)?))
}

fn emit_raw(target: &Target<'_>, span: Span, key: &str, value: RawValue) -> TokenStream {
    match (target, value) {
        (_, RawValue::Required(v)) => quote_spanned! {span=> .attr(#key,#v) },
        (Target::Generated { .. }, RawValue::Optional(v)) => {
            quote_spanned! {span=> .__sofi_raw_optional(#key,#v) }
        }
        (Target::Generated { .. }, RawValue::Flag(v)) => {
            quote_spanned! {span=> .__sofi_raw_flag(#key,#v) }
        }
        #[cfg(feature = "experimental-components")]
        (Target::Local(_), RawValue::Optional(v)) => {
            quote_spanned! {span=> .attr_optional(#key,#v) }
        }
        #[cfg(feature = "experimental-components")]
        (Target::Local(_), RawValue::Flag(v)) => quote_spanned! {span=> .attr_flag(#key,#v) },
    }
}

enum RawValue {
    Required(TokenStream),
    Optional(TokenStream),
    Flag(TokenStream),
}
impl RawValue {
    fn parse(
        input: ParseStream<'_>,
        assigned: bool,
        key: &str,
        parent: Option<ParentSlots<'_>>,
    ) -> Result<Self> {
        match (assigned, input.peek(token::Bracket)) {
            (true, false) => checked_value(input, key, parent).map(Self::Required),
            (true, true) => bracket(input).map(|v| Self::Optional(v.into_token_stream())),
            (false, true) => bracket(input).map(|v| Self::Flag(v.into_token_stream())),
            (false, false) => Ok(Self::Flag(quote!(true))),
        }
    }
}
#[cfg(feature = "experimental-htmx")]
impl From<htmx::Swap> for RawValue {
    fn from(swap: htmx::Swap) -> Self {
        match swap {
            htmx::Swap::Required(v) => Self::Required(v),
            htmx::Swap::Optional(v) => Self::Optional(v),
        }
    }
}

fn typed_setter(
    input: ParseStream<'_>,
    setter: &Setter,
    attr: &NamedAttribute<'_>,
    parent: Option<ParentSlots<'_>>,
) -> Result<TokenStream> {
    let mut method = setter.method.clone();
    method.set_span(attr.tokens.span());
    let arg = match (attr.assigned, setter.flag, input.peek(token::Bracket)) {
        (false, false, _) => {
            return Err(Error::new_spanned(
                attr.tokens,
                format!("attribute `{}` requires a value", attr.key),
            ));
        }
        (_, _, true) => bracket_argument(input, attr.assigned, setter.flag)?,
        (true, _, false) => checked_value(input, attr.key, parent)?,
        (false, true, false) => quote!(true),
    };
    Ok(quote! { .#method(#arg) })
}

fn checked_value(
    input: ParseStream<'_>,
    key: &str,
    parent: Option<ParentSlots<'_>>,
) -> Result<TokenStream> {
    if key == "slot" && parent.is_some() && input.peek(LitStr) {
        let literal = input.parse::<LitStr>()?;
        check_slot(parent, &literal)?;
        return Ok(literal.into_token_stream());
    }
    value(input)
}
fn bracket_argument(input: ParseStream<'_>, assigned: bool, flag: bool) -> Result<TokenStream> {
    let expr = bracket(input)?;
    let span = expr.span();
    Ok(match (assigned, flag) {
        (false, _) => {
            quote_spanned! {span=> ::core::convert::identity::<::core::primitive::bool>(#expr) }
        }
        (true, true) => quote! { #expr },
        (true, false) => {
            quote_spanned! {span=> ::core::convert::identity::<::core::option::Option<_>>(#expr) }
        }
    })
}
pub(crate) fn value(input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) {
        let buf = Ident::new("__sofi_attr", Span::mixed_site());
        let stmts = parse::attr_directive(&buf, input)?;
        return Ok(quote! {{
            #[allow(unused_mut)]
            let mut #buf = ::std::string::String::new();
            #stmts
            #buf
        }});
    }
    if input.peek(token::Paren) {
        let inner;
        parenthesized!(inner in input);
        return Ok(inner.parse::<Expr>()?.into_token_stream());
    }
    Ok(input.parse::<Lit>()?.into_token_stream())
}
