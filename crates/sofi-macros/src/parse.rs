//! Walk markup positions only; syn consumes Rust headers and match patterns.
use crate::lower;
use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote};
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use syn::{
    Expr, Ident, Lit, LitStr, Pat, Path, Result, Stmt, Token, braced, bracketed,
    ext::IdentExt,
    parenthesized,
    parse::{ParseStream, Parser},
    token,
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
    pub(super) fn setter<'a>(&'a self, globals: &'a Attributes, key: &str) -> Option<&'a Attr> {
        self.attrs.get(key).or_else(|| globals.get(key).filter(|_| !self.excluded.contains(key)))
    }

    pub(super) fn names<'a>(&'a self, globals: &'a Attributes) -> impl Iterator<Item = &'a String> {
        self.attrs.keys().chain(
            globals
                .keys()
                .filter(|name| !self.excluded.contains(*name) && !self.attrs.contains_key(*name)),
        )
    }
}
struct RawElement {
    ty: Ident,
    children: bool,
    excluded: TokenStream,
    attrs: TokenStream,
}
pub(super) type Resolved<'a> = (&'a Attributes, &'a Element, Option<&'a BTreeSet<String>>);
pub(super) struct Kit {
    pub(super) data_attributes: Option<BTreeSet<String>>,
    pub(super) path: Path,
    globals_raw: TokenStream,
    globals: Option<Attributes>,
    raw_tags: BTreeMap<String, RawElement>,
    parsed_tags: BTreeMap<String, Element>,
}
impl Kit {
    pub(super) fn tag_names(&self) -> impl Iterator<Item = &String> {
        self.raw_tags.keys()
    }

    pub(super) fn resolve_element(&mut self, tag: &str) -> Result<Option<Resolved<'_>>> {
        resolve_in(self, tag)
    }
}

fn resolve_in<'a>(kit: &'a mut Kit, tag: &str) -> Result<Option<Resolved<'a>>> {
    let Some(raw) = kit.raw_tags.get(tag) else {
        return Ok(None);
    };
    if kit.globals.is_none() {
        kit.globals = Some(parse_attributes.parse2(kit.globals_raw.clone())?);
    }
    if let Entry::Vacant(slot) = kit.parsed_tags.entry(tag.to_owned()) {
        slot.insert(parse_raw_element(raw)?);
    }
    Ok(kit
        .globals
        .as_ref()
        .zip(kit.parsed_tags.get(tag))
        .map(|(globals, element)| (globals, element, kit.data_attributes.as_ref())))
}
fn sequence<T, C: FromIterator<T>>(
    input: ParseStream<'_>,
    mut next: impl FnMut() -> Result<T>,
) -> Result<C> {
    std::iter::from_fn(|| (!input.is_empty()).then(&mut next)).collect()
}
pub(super) type Attributes = BTreeMap<String, Attr>;
fn parse_attributes(input: ParseStream<'_>) -> Result<Attributes> {
    sequence(input, || {
        Ok((
            input.parse::<LitStr>()?.value(),
            Attr {
                method: input.call(Ident::parse_any)?,
                flag: input.parse::<syn::LitBool>()?.value,
            },
        ))
    })
}
fn parse_names(input: ParseStream<'_>) -> Result<BTreeSet<String>> {
    sequence(input, || input.parse::<LitStr>().map(|s| s.value()))
}
fn row_stub(input: ParseStream<'_>) -> Result<(String, RawElement)> {
    let name = input.parse::<LitStr>()?.value();
    let ty = input.call(Ident::parse_any)?;
    let children = input.parse::<syn::LitBool>()?.value;
    let excluded_buf;
    bracketed!(excluded_buf in input);
    let excluded = excluded_buf.parse::<TokenStream>()?;
    let attrs_buf;
    braced!(attrs_buf in input);
    let attrs = attrs_buf.parse::<TokenStream>()?;
    Ok((name, RawElement { ty, children, excluded, attrs }))
}
fn parse_raw_element(raw: &RawElement) -> Result<Element> {
    Ok(Element {
        ty: raw.ty.clone(),
        children: raw.children,
        attrs: parse_attributes.parse2(raw.attrs.clone())?,
        excluded: parse_names.parse2(raw.excluded.clone())?,
    })
}
fn parse_kit(input: ParseStream<'_>) -> Result<Kit> {
    let path = input.parse()?;
    input.parse::<Token![;]>()?;
    let rows;
    bracketed!(rows in input);
    let globals_buf;
    braced!(globals_buf in rows);
    let globals_raw = globals_buf.parse::<TokenStream>()?;
    rows.parse::<Token![;]>()?;
    let data_attributes = if rows.peek(token::Bracket) {
        let names;
        bracketed!(names in rows);
        Some(parse_names(&names)?)
    } else {
        None
    };
    let raw_tags = sequence(&rows, || row_stub(&rows))?;
    Ok(Kit {
        path,
        data_attributes,
        globals_raw,
        globals: None,
        raw_tags,
        parsed_tags: BTreeMap::new(),
    })
}
pub(super) fn template(input: ParseStream<'_>) -> Result<TokenStream> {
    let mut kit = parse_kit(input)?;
    let body = body(&mut kit, input)?;
    Ok(quote! { ::maud::html! { #body } })
}
pub(super) fn body(kit: &mut Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    sequence(input, || one(Context::Markup(kit), input))
}

enum Context<'a> {
    Markup(&'a mut Kit),
    NativeAttribute,
    BuilderAttribute(&'a Ident),
}
impl Context<'_> {
    fn reborrow(&mut self) -> Context<'_> {
        match self {
            Self::Markup(kit) => Context::Markup(kit),
            Self::NativeAttribute => Context::NativeAttribute,
            Self::BuilderAttribute(buf) => Context::BuilderAttribute(buf),
        }
    }
}

fn block(mut context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let inner;
    braced!(inner in input);
    let markup: TokenStream = sequence(&inner, || one(context.reborrow(), &inner))?;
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
fn markup(kit: &mut Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Ident::peek_any) {
        return named(kit, input);
    }
    if input.peek(Token![.]) || input.peek(Token![#]) {
        return native(kit, input, &TokenStream::new());
    }
    Ok(input.parse::<TokenTree>()?.into_token_stream())
}
fn named(kit: &mut Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    let (tag, tokens) = lower::name(input)?;
    if tag.contains('-') {
        lower::element(kit, input, &tag, &tokens)
    } else {
        native(kit, input, &tokens)
    }
}
fn native(kit: &mut Kit, input: ParseStream<'_>, tag: &TokenStream) -> Result<TokenStream> {
    let attrs: TokenStream = std::iter::from_fn(|| {
        (!input.is_empty() && !input.peek(Token![;]) && !input.peek(token::Brace))
            .then(|| native_attr(kit, input))
    })
    .collect::<Result<_>>()?;
    let end = if input.peek(token::Brace) {
        block(Context::Markup(kit), input)?
    } else {
        input.parse::<Option<Token![;]>>()?.into_token_stream()
    };
    Ok(quote! { #tag #attrs #end })
}
fn native_attr(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    #[cfg(not(feature = "experimental-htmx"))]
    let _ = kit;
    #[cfg(feature = "experimental-htmx")]
    if input.peek(Ident::peek_any) || input.peek(LitStr) {
        return native_name(kit, input);
    }
    // Groups and directive bodies in attribute values are not element positions.
    let value_follows = input.peek(Token![=]) || input.peek(Token![.]) || input.peek(Token![#]);
    let first = input.parse::<TokenTree>()?;
    if !value_follows || input.is_empty() {
        return Ok(first.into_token_stream());
    }
    #[cfg(feature = "experimental-htmx")]
    if !matches!(&first, TokenTree::Punct(p) if p.as_char() == '=') && input.peek(Ident::peek_any) {
        // A hyphenated class or id is one name, not a series of attributes.
        let (_, name) = lower::name(input)?;
        return Ok(quote! { #first #name });
    }
    let value = one(Context::NativeAttribute, input)?;
    Ok(quote! { #first #value })
}
#[cfg(feature = "experimental-htmx")]
fn native_name(kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    let (key, tokens) = lower::name(input)?;
    lower::check_data(kit.data_attributes.as_ref(), &tokens, &key)?;
    crate::htmx::validate(&tokens, &key, input.peek(Token![=]))?;
    if key != "hx-swap" {
        return Ok(tokens);
    }
    input.parse::<Token![=]>()?;
    let (optional, value) = crate::htmx::swap_value(input)?;
    Ok(if optional {
        quote! { #tokens = [#value] }
    } else {
        quote! { #tokens = (#value) }
    })
}
fn directive(mut context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let at = marker(&context, input)?;
    if input.peek(Token![let]) {
        let stmt = input.parse::<Stmt>()?;
        return Ok(quote! { #at #stmt });
    }
    let mut tokens = branch(context.reborrow(), input, at)?;
    while input.peek(Token![@]) && input.peek2(Token![else]) {
        let next = marker(&context, input)?;
        branch(context.reborrow(), input, next)?.to_tokens(&mut tokens);
    }
    Ok(tokens)
}
fn marker(context: &Context<'_>, input: ParseStream<'_>) -> Result<Option<Token![@]>> {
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
fn match_body(mut context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let arms;
    braced!(arms in input);
    let markup: TokenStream = sequence(&arms, || arm(context.reborrow(), &arms))?;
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
    let is_builder = matches!(context, Context::BuilderAttribute(_));
    let body = one(context, input)?;
    let body = if is_builder {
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
                    "x-tag" Tag false ["abc"] { "abz" local true }
                ]
                x-tag abc;
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "unknown attribute `abc` on `x-tag`; did you mean `abb`?");
    }

    #[test]
    fn native_only_template_skips_parsing_globals_and_unused_element_schemas() {
        let lowered = template
            .parse2(quote! {
                kit; [{ invalid globals };
                    "x-unused" Unused false [invalid excluded] { invalid attrs }
                ]
                div { span { "ok" } }
            })
            .unwrap();
        let expected = quote! { ::maud::html! { div { span { "ok" } } } };
        assert_eq!(lowered.to_string(), expected.to_string());
    }

    #[test]
    fn repeated_and_nested_custom_elements_reuse_parsed_schema() {
        let lowered = template
            .parse2(quote! {
                kit; [{ "title" title false };
                    "x-card" Card true [] { "variant" variant false }
                    "x-unused" Unused false [123] { 456 }
                ]
                x-card variant="primary" {
                    x-card title="inner" variant="secondary";
                }
                x-card variant="ghost";
            })
            .unwrap();
        let expected = quote! { ::maud::html! {
            ({
                use kit::__SofiElement as _;
                kit::Card::new().variant("primary").__sofi_children(::maud::html! {
                    ({ use kit::__SofiElement as _; kit::Card::new().title("inner").variant("secondary") })
                })
            })
            ({ use kit::__SofiElement as _; kit::Card::new().variant("ghost") })
        } };
        assert_eq!(lowered.to_string(), expected.to_string());

        let mut parsed = parse_kit
            .parse2(quote! {
                kit; [{ "title" title false };
                    "x-card" Card true [] { "variant" variant false }
                    "x-unused" Unused false [123] { 456 }
                ]
            })
            .unwrap();
        assert!(parsed.globals.is_none());
        assert!(parsed.parsed_tags.is_empty());

        let first = parsed.resolve_element("x-card").unwrap().unwrap().1.ty.clone();
        assert_eq!(first, "Card");
        assert!(parsed.globals.is_some());
        assert_eq!(parsed.parsed_tags.len(), 1);

        let second = parsed.resolve_element("x-card").unwrap().unwrap().1.ty.clone();
        assert_eq!(second, "Card");
        assert_eq!(parsed.parsed_tags.len(), 1);
    }

    #[test]
    fn unknown_tag_hint_uses_raw_names_without_parsing_schemas() {
        let error = template
            .parse2(quote! {
                kit; [{ invalid globals };
                    "x-card" Card true [invalid excluded] { invalid attrs }
                ]
                x-cart;
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "unknown custom element `x-cart`; did you mean `x-card`?");
    }

    #[test]
    fn unknown_attribute_hint_matches_when_other_elements_stay_unparsed() {
        let error = template
            .parse2(quote! {
                kit; [{ "title" title false "tabindex" tabindex false };
                    "x-card" Card true ["tabindex"] { "variant" variant false }
                    "x-unused" Unused false [invalid] { invalid }
                ]
                x-card variants="primary";
            })
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "unknown attribute `variants` on `x-card`; did you mean `variant`?"
        );
    }
}
