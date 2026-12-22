//! Walk markup positions only; syn consumes Rust headers and match patterns.
use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote};
use syn::{
    Expr, Ident, Lit, LitStr, Pat, Result, Stmt, Token, braced, ext::IdentExt, parenthesized,
    parse::ParseStream, token,
};

#[cfg(feature = "experimental-htmx")]
use crate::htmx;
use crate::{
    attribute, lower,
    schema::{self, Kit, ParentSlots, sequence},
};

pub(crate) fn template(input: ParseStream<'_>) -> Result<TokenStream> {
    let kit = schema::parse(input)?;
    let body = body(&kit, None, input)?;
    Ok(quote! { ::maud::html! { #body } })
}
pub(crate) fn body(
    kit: &Kit,
    parent: Option<ParentSlots<'_>>,
    input: ParseStream<'_>,
) -> Result<TokenStream> {
    sequence(input, || node(Context::Markup(kit, parent), input))
}

#[derive(Clone, Copy)]
enum Context<'a> {
    Markup(&'a Kit, Option<ParentSlots<'a>>),
    NativeAttribute,
    BuilderAttribute(&'a Ident),
}

fn block(context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let inner;
    braced!(inner in input);
    let markup: TokenStream = sequence(&inner, || node(context, &inner))?;
    Ok(quote! { { #markup } })
}
fn node(context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) {
        return directive(context, input);
    }
    if !matches!(context, Context::NativeAttribute) && input.peek(token::Brace) {
        return block(context, input);
    }
    match context {
        Context::Markup(kit, parent) => markup(kit, parent, input),
        Context::BuilderAttribute(buf) => attr_value(buf, input),
        Context::NativeAttribute => Ok(input.parse::<TokenTree>()?.into_token_stream()),
    }
}
fn markup(
    kit: &Kit,
    parent: Option<ParentSlots<'_>>,
    input: ParseStream<'_>,
) -> Result<TokenStream> {
    if input.peek(Ident::peek_any) {
        return named_element(kit, parent, input);
    }
    if input.peek(Token![.]) || input.peek(Token![#]) {
        return native_element(kit, parent, input, &TokenStream::new());
    }
    Ok(input.parse::<TokenTree>()?.into_token_stream())
}
fn named_element(
    kit: &Kit,
    parent: Option<ParentSlots<'_>>,
    input: ParseStream<'_>,
) -> Result<TokenStream> {
    let tag: attribute::Name = input.parse()?;
    if tag.text.contains('-') {
        lower::element(kit, parent, input, &tag)
    } else {
        native_element(kit, parent, input, &tag.tokens)
    }
}
fn native_element(
    kit: &Kit,
    parent: Option<ParentSlots<'_>>,
    input: ParseStream<'_>,
    tag: &TokenStream,
) -> Result<TokenStream> {
    let attrs: TokenStream = std::iter::from_fn(|| {
        (!input.is_empty() && !input.peek(Token![;]) && !input.peek(token::Brace))
            .then(|| native_attr(kit, parent, input))
    })
    .collect::<Result<_>>()?;
    let end = if input.peek(token::Brace) {
        block(Context::Markup(kit, None), input)?
    } else {
        input.parse::<Option<Token![;]>>()?.into_token_stream()
    };
    Ok(quote! { #tag #attrs #end })
}
fn native_attr(
    kit: &Kit,
    parent: Option<ParentSlots<'_>>,
    input: ParseStream<'_>,
) -> Result<TokenStream> {
    if input.peek(Ident::peek_any) || input.peek(LitStr) {
        return checked_native_attribute(kit, parent, input);
    }
    // Groups and directive bodies in attribute values are not element positions.
    let value_follows = input.peek(Token![=]) || input.peek(Token![.]) || input.peek(Token![#]);
    let first = input.parse::<TokenTree>()?;
    if !value_follows || input.is_empty() {
        return Ok(first.into_token_stream());
    }
    if !matches!(&first, TokenTree::Punct(p) if p.as_char() == '=') && input.peek(Ident::peek_any) {
        // A hyphenated class or id is one name, not a series of attributes.
        let name = input.parse::<attribute::Name>()?.tokens;
        return Ok(quote! { #first #name });
    }
    let value = node(Context::NativeAttribute, input)?;
    Ok(quote! { #first #value })
}
fn checked_native_attribute(
    kit: &Kit,
    parent: Option<ParentSlots<'_>>,
    input: ParseStream<'_>,
) -> Result<TokenStream> {
    let attribute::Name { text: key, tokens } = input.parse()?;
    #[cfg(feature = "experimental-htmx")]
    if let Some(swap) = htmx::attribute(kit, input, &tokens, &key)? {
        return Ok(quote! { #tokens #swap });
    }
    #[cfg(not(feature = "experimental-htmx"))]
    let _: &Kit = kit;
    if key == "slot" && parent.is_some() && input.peek(Token![=]) {
        return native_slot(parent, &tokens, input);
    }
    Ok(tokens)
}
fn native_slot(
    parent: Option<ParentSlots<'_>>,
    tokens: &TokenStream,
    input: ParseStream<'_>,
) -> Result<TokenStream> {
    let eq = input.parse::<Token![=]>()?;
    if !input.peek(LitStr) {
        return Ok(quote! { #tokens #eq });
    }
    let literal = input.parse::<LitStr>()?;
    attribute::check_slot(parent, &literal)?;
    Ok(quote! { #tokens #eq #literal })
}
fn directive(context: Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let at = marker(context, input)?;
    if input.peek(Token![let]) {
        let stmt = input.parse::<Stmt>()?;
        return Ok(quote! { #at #stmt });
    }
    let first = branch(context, input, at.as_ref())?;
    let rest = std::iter::from_fn(|| {
        (input.peek(Token![@]) && input.peek2(Token![else]))
            .then(|| marker(context, input).and_then(|next| branch(context, input, next.as_ref())))
    });
    std::iter::once(Ok(first)).chain(rest).collect()
}
fn marker(context: Context<'_>, input: ParseStream<'_>) -> Result<Option<Token![@]>> {
    let at = input.parse::<Token![@]>()?;
    // Native Maud keeps `@`; builder values lower to ordinary Rust statements.
    Ok(match context {
        Context::Markup(_, _) | Context::NativeAttribute => Some(at),
        Context::BuilderAttribute(_) => None,
    })
}
fn branch(
    context: Context<'_>,
    input: ParseStream<'_>,
    at: Option<&Token![@]>,
) -> Result<TokenStream> {
    let otherwise = input.parse::<Option<Token![else]>>()?;
    let is_match = input.peek(Token![match]);
    let header =
        (otherwise.is_none() || input.peek(Token![if])).then(|| header(input)).transpose()?;
    let body = match context {
        Context::NativeAttribute => input.parse::<TokenTree>()?.into_token_stream(),
        Context::Markup(_, _) | Context::BuilderAttribute(_) if is_match => {
            match_body(context, input)?
        }
        Context::Markup(_, _) | Context::BuilderAttribute(_) => block(context, input)?,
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
    let is_builder = matches!(context, Context::BuilderAttribute(_));
    let body = node(context, input)?;
    let body = if is_builder {
        quote! { { #body } }
    } else {
        body
    };
    let comma = input.parse::<Option<Token![,]>>()?;
    Ok(quote! { #pat #guard #arrow #body #comma })
}
pub(crate) fn attr_directive(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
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
        let literal: LitStr = input.parse()?;
        return Ok(quote! { #buf.push_str(#literal); });
    }
    if input.peek(Lit) {
        return Ok(write_fmt(buf, input.parse::<Lit>()?));
    }
    Err(input.error("expected literal, `(expr)`, `{ ... }`, or `@` directive in attribute value"))
}

#[cfg(test)]
mod tests {
    use quote::quote;
    use syn::parse::Parser;

    use crate::{parse::template, schema};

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

        let parsed = schema::parse
            .parse2(quote! {
                kit; [{ "title" title false };
                    "x-card" Card true [] { "variant" variant false }
                    "x-unused" Unused false [123] { 456 }
                ]
            })
            .unwrap();
        let first = parsed.element("x-card").unwrap().unwrap();
        let second = parsed.element("x-card").unwrap().unwrap();
        assert!(core::ptr::eq(first.setter("variant").unwrap(), second.setter("variant").unwrap()));
        assert!(core::ptr::eq(first.setter("title").unwrap(), second.setter("title").unwrap()));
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

    #[test]
    fn validates_static_slot_literals_against_parent_cem_slots() {
        let schema = quote! {
            kit; [{ "slot" slot false };
                "x-card" Card true [] ["footer" "header"] {}
                "x-badge" Badge true [] [] {}
            ]
        };
        template
            .parse2(quote! {
                #schema
                x-card {
                    span slot="header" { "Title" }
                    x-badge slot="footer";
                    span slot=(dynamic_slot) {}
                    span slot=[maybe_slot] {}
                    div { span slot="nested-native-ok" {} }
                    @if show { x-badge slot="header"; }
                }
                x-badge { span slot="no-cem-slots-ok" {} }
            })
            .unwrap();

        let native_err = template
            .parse2(quote! {
                #schema
                x-card { span slot="headr" {} }
            })
            .unwrap_err();
        assert_eq!(
            native_err.to_string(),
            "unknown slot `headr` on `x-card`; did you mean `header`? (valid slots: `footer`, `header`)"
        );

        let custom_err = template
            .parse2(quote! {
                #schema
                x-card { @match mode { _ => x-badge slot="unknown"; } }
            })
            .unwrap_err();
        assert_eq!(
            custom_err.to_string(),
            "unknown slot `unknown` on `x-card` (valid slots: `footer`, `header`)"
        );
    }
}
