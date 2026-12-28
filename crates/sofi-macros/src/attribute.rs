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

#[cfg(feature = "htmx")]
use crate::htmx;
use crate::{
    local,
    lower::Target,
    parse,
    schema::{self, ParentSlots, Setter, SetterKind},
};

pub(crate) struct Name {
    pub text: String,
    pub tokens: TokenStream,
}

impl Parse for Name {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        name_tokens(input).map(Self::from_tokens)
    }
}

impl Name {
    fn from_tokens(tokens: TokenStream) -> Self {
        let text = tokens.clone().into_iter().map(spelling).collect();
        Self { text, tokens }
    }

    // Raw escapes belong to Rust, not to the HTML name or schema key. `unraw`
    // retains the source span. Leave shorthand values and Rust expressions alone.
    pub(crate) fn markup(input: ParseStream<'_>) -> Result<Self> {
        let tokens = name_tokens(input)?.into_iter().map(|token| match token {
            TokenTree::Ident(ident) => TokenTree::Ident(ident.unraw()),
            TokenTree::Group(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => token,
        });
        Ok(Self::from_tokens(tokens.collect()))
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
pub(crate) fn has_prefix(name: &str, prefix: &str) -> bool {
    name.split_at_checked(prefix.len()).is_some_and(|(head, _)| head.eq_ignore_ascii_case(prefix))
}
fn allows_raw(key: &str) -> bool {
    is_global(key)
        || ["data-", "aria-", "hx-"].iter().any(|prefix| has_prefix(key, prefix))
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
    let text = LitStr::new(&text, span);
    match (target, attr.kind) {
        (Target::Generated { .. }, Shorthand::Id) => quote_spanned! {span=> .attr("id", #text) },
        (Target::Generated { .. }, Shorthand::Class) => quote_spanned! {span=> .add_class(#text) },
        (Target::Generated { .. }, Shorthand::ClassIf(flag)) => {
            quote_spanned! {span=> .add_class(::core::convert::identity::<::core::primitive::bool>(#flag).then_some(#text)) }
        }
        (Target::Local(_), Shorthand::Id) => quote_spanned! {span=> .id(#text) },
        (Target::Local(_), Shorthand::Class) => quote_spanned! {span=> .class(#text) },
        (Target::Local(_), Shorthand::ClassIf(flag)) => {
            quote_spanned! {span=> .class_if(#text, #flag) }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Assignment {
    Assigned,
    Bare,
}

struct NamedAttribute<'a> {
    #[cfg(feature = "htmx")]
    kit: &'a schema::Kit,
    key: &'a str,
    tokens: &'a TokenStream,
    assignment: Assignment,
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
    markup: &mut parse::Markup<'_>,
    input: ParseStream<'_>,
) -> Result<TokenStream> {
    if input.peek(Token![.]) || input.peek(Token![#]) {
        return input.parse().map(|attr| shorthand(target, attr));
    }
    let name = match target {
        Target::Generated { tag, schema } => {
            let name = Name::markup(input)?;
            crate::completion::complete_custom_attr(markup, tag, schema, &name);
            name
        }
        // Local prop names are Rust setter identifiers, including raw keywords.
        Target::Local(_) => input.parse()?,
    };
    let parent = markup.parent;
    let Name { text: key, tokens } = name;
    #[cfg(feature = "htmx")]
    if let Some(swap) = htmx::attribute(markup.kit, input, &tokens, &key)? {
        return Ok(emit_swap(target, tokens.span(), &key, swap));
    }
    let attr = NamedAttribute {
        #[cfg(feature = "htmx")]
        kit: markup.kit,
        key: &key,
        tokens: &tokens,
        assignment: if input.parse::<Option<Token![=]>>()?.is_some() {
            Assignment::Assigned
        } else {
            Assignment::Bare
        },
    };
    match target {
        Target::Generated { tag, schema } => {
            let setter = resolve_setter(input, &attr, tag, schema)?;
            setter
                .map(|method| typed_setter(input, method, &attr, parent))
                .unwrap_or_else(|| raw_attribute(target, input, &attr, parent))
        }
        Target::Local(_) if !allows_raw(&key) || matches!(key.as_str(), "id" | "class") => {
            local::prop_setter(input, &key, tokens.span(), attr.assignment)
        }
        Target::Local(_) => raw_attribute(target, input, &attr, parent),
    }
}

#[cfg(feature = "htmx")]
fn emit_swap(target: &Target<'_>, span: Span, key: &str, swap: htmx::Swap) -> TokenStream {
    // Validate htmx first, then honor the schema instead of bypassing its type.
    if let Target::Generated { schema, .. } = target
        && let Some(setter) = schema.setter(key)
    {
        let mut method = setter.method.clone();
        method.set_span(span);
        let value = swap_setter_value(swap);
        return quote_spanned! {span=> .#method(#value) };
    }
    emit_raw(target, span, key, swap.into())
}

#[cfg(feature = "htmx")]
fn swap_setter_value(swap: htmx::Swap) -> TokenStream {
    match swap {
        htmx::Swap::Literal(value) => value,
        htmx::Swap::Required(value) => quote!(::std::string::ToString::to_string(&#value)),
        htmx::Swap::Optional(value) => {
            quote!((#value).as_ref().map(::std::string::ToString::to_string))
        }
    }
}

fn resolve_setter<'a>(
    input: ParseStream<'_>,
    attr: &NamedAttribute<'_>,
    tag: &str,
    schema: &'a schema::Element<'_>,
) -> Result<Option<&'a Setter>> {
    if attr.assignment == Assignment::Bare && input.peek(Token![?]) && input.peek2(token::Bracket) {
        input.parse::<Token![?]>()?;
    }
    let key = attr.key;
    match schema.setter(key) {
        Some(setter) => Ok(Some(setter)),
        None if allows_raw(key) => Ok(None),
        None => {
            #[cfg(feature = "htmx")]
            htmx::check_prefix(attr.kit, key, attr.tokens)?;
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
    let NamedAttribute { key, tokens, .. } = *attr;
    if !sofi_types::element::is_attribute_name(key) {
        return Err(Error::new_spanned(tokens, format!("invalid raw attribute name `{key}`")));
    }
    if attr.assignment == Assignment::Bare
        && is_global(key)
        && matches!(target, Target::Generated { .. })
    {
        return Err(Error::new_spanned(tokens, format!("attribute `{key}` requires a value")));
    }
    Ok(emit_raw(target, tokens.span(), key, RawValue::parse(input, attr, parent)?))
}

fn emit_raw(target: &Target<'_>, span: Span, key: &str, value: RawValue) -> TokenStream {
    let key = LitStr::new(key, span);
    match (target, value) {
        (_, RawValue::Required(v)) => quote_spanned! {span=> .attr(#key,#v) },
        (Target::Generated { .. }, RawValue::Optional(v)) => {
            quote_spanned! {span=> .__sofi_raw_optional(#key,#v) }
        }
        (Target::Generated { .. }, RawValue::Flag(v)) => {
            quote_spanned! {span=> .__sofi_raw_flag(#key,#v) }
        }
        (Target::Local(_), RawValue::Optional(v)) => {
            quote_spanned! {span=> .attr_optional(#key,#v) }
        }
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
        attr: &NamedAttribute<'_>,
        parent: Option<ParentSlots<'_>>,
    ) -> Result<Self> {
        let (key, span) = (attr.key, attr.tokens.span());
        match (attr.assignment, input.peek(token::Bracket)) {
            (Assignment::Assigned, false) => checked_value(input, key, parent).map(Self::Required),
            (Assignment::Assigned, true) => bracket(input).map(|v| Self::Optional(quote!(#v))),
            (Assignment::Bare, true) => bracket(input).map(|v| Self::Flag(quote!(#v))),
            (Assignment::Bare, false) => Ok(Self::Flag(quote_spanned! {span=> true })),
        }
    }
}
#[cfg(feature = "htmx")]
impl From<htmx::Swap> for RawValue {
    fn from(swap: htmx::Swap) -> Self {
        match swap {
            htmx::Swap::Literal(v) | htmx::Swap::Required(v) => Self::Required(v),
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
    let span = attr.tokens.span();
    let mut method = setter.method.clone();
    method.set_span(span);
    let arg = match (attr.assignment, setter.kind, input.peek(token::Bracket)) {
        (Assignment::Bare, SetterKind::Value, _) => {
            return Err(Error::new_spanned(
                attr.tokens,
                format!("attribute `{}` requires a value", attr.key),
            ));
        }
        (Assignment::Bare, SetterKind::Flag, true) => {
            bracket_argument(input, BracketMode::BoolFlag)?
        }
        (Assignment::Assigned, SetterKind::Flag, true) => {
            bracket_argument(input, BracketMode::OptionalFlag)?
        }
        (Assignment::Assigned, SetterKind::Value, true) => {
            bracket_argument(input, BracketMode::OptionalValue)?
        }
        (Assignment::Assigned, SetterKind::Flag | SetterKind::Value, false) => {
            checked_value(input, attr.key, parent)?
        }
        (Assignment::Bare, SetterKind::Flag, false) => quote_spanned! {span=> true },
    };
    Ok(quote_spanned! {span=> .#method(#arg) })
}

fn checked_value(
    input: ParseStream<'_>,
    key: &str,
    parent: Option<ParentSlots<'_>>,
) -> Result<TokenStream> {
    if key == "style" && input.peek(token::Brace) {
        return style(input);
    }
    if key == "slot" && parent.is_some() && input.peek(LitStr) {
        let literal = input.parse::<LitStr>()?;
        check_slot(parent, &literal)?;
        return Ok(literal.into_token_stream());
    }
    value(input)
}
pub(crate) fn style_body(body: ParseStream<'_>) -> Result<TokenStream> {
    if body.is_empty() {
        return Err(body.error("expected a CSS declaration `property: value;`"));
    }
    let entries: Vec<_> = schema::sequence(body, || declaration(body))?;
    let pattern: String = entries.iter().map(|(part, _)| part.as_str()).collect();
    let values = entries.iter().map(|(_, value)| value);
    Ok(quote! { ::std::format!(#pattern, #(#values),*) })
}

pub(crate) fn style(input: ParseStream<'_>) -> Result<TokenStream> {
    let body;
    syn::braced!(body in input);
    style_body(&body)
}

fn declaration(input: ParseStream<'_>) -> Result<(String, Expr)> {
    let prefix = input.parse::<Option<Token![-]>>()?;
    let custom = input.parse::<Option<Token![-]>>()?;
    let parts = syn::punctuated::Punctuated::<_, Token![-]>::parse_separated_nonempty_with(
        input,
        |stream| {
            stream
                .call(Ident::parse_any)
                .map(|id| id.unraw())
                .map_err(|_| stream.error("expected a CSS property name"))
        },
    )?;
    let property = Name::from_tokens(quote! { #prefix #custom #parts }).text;
    input.parse::<Token![:]>().map_err(|_| input.error("expected `:` after CSS property"))?;
    if input.is_empty() || input.peek(Token![;]) {
        return Err(input.error("expected a Rust expression for CSS value"));
    }
    let value = input.parse()?;
    input.parse::<Token![;]>().map_err(|_| input.error("expected `;` after CSS value"))?;
    Ok((format!("{property}:{{}};"), value))
}

#[derive(Clone, Copy)]
enum BracketMode {
    BoolFlag,
    OptionalFlag,
    OptionalValue,
}

fn bracket_argument(input: ParseStream<'_>, mode: BracketMode) -> Result<TokenStream> {
    let expr = bracket(input)?;
    let span = expr.span();
    Ok(match mode {
        BracketMode::BoolFlag => {
            quote_spanned! {span=> ::core::convert::identity::<::core::primitive::bool>(#expr) }
        }
        BracketMode::OptionalFlag => quote! { #expr },
        BracketMode::OptionalValue => {
            quote_spanned! {span=> ::core::convert::identity::<::core::option::Option<_>>(#expr) }
        }
    })
}
pub(crate) fn value(input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) {
        let span = input.span();
        let buf = Ident::new("__sofi_attr", span.resolved_at(Span::mixed_site()));
        let stmts = parse::attr_directive(&buf, input)?;
        return Ok(quote_spanned! {span=> {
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
