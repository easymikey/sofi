//! Lower custom elements to the exact types and setters allocated by codegen.
#[cfg(feature = "experimental-components")]
use crate::local;
use crate::parse::{self, Kit, Resolved};
use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote, quote_spanned};
use syn::{
    Error, Expr, Ident, Lit, LitInt, LitStr, Result, Token, braced, bracketed, ext::IdentExt,
    parenthesized, parse::ParseStream, spanned::Spanned, token,
};

pub(super) fn name(input: ParseStream<'_>) -> Result<(String, TokenStream)> {
    if !fragment(input) {
        return Err(input.error("expected a Maud name"));
    }
    let first = input.parse::<TokenTree>()?;
    let tail = std::iter::from_fn(|| {
        (input.peek(Token![-]) || input.peek(Token![:])).then(|| name_tail(input))
    })
    .collect::<Result<TokenStream>>()?;
    let tokens = quote! { #first #tail };
    let text = tokens.clone().into_iter().map(spelling).collect();
    Ok((text, tokens))
}
fn spelling(token: TokenTree) -> String {
    let TokenTree::Literal(literal) = token else { return token.to_string() };
    syn::parse2::<LitStr>(literal.to_token_stream())
        .map(|s| s.value())
        .unwrap_or_else(|_| literal.to_string())
}
fn fragment(input: ParseStream<'_>) -> bool {
    input.peek(Ident::peek_any) || input.peek(LitStr) || input.peek(LitInt)
}
fn name_tail(input: ParseStream<'_>) -> Result<TokenStream> {
    let sep = if input.peek(Token![::]) {
        input.parse::<Token![::]>()?.into_token_stream()
    } else {
        input.parse::<TokenTree>()?.into_token_stream()
    };
    let part = fragment(input).then(|| input.parse::<TokenTree>()).transpose()?;
    Ok(quote! { #sep #part })
}
pub(super) fn bracket(input: ParseStream<'_>) -> Result<Expr> {
    let inner;
    bracketed!(inner in input);
    inner.parse()
}
fn class(input: ParseStream<'_>) -> Result<TokenStream> {
    input.parse::<Token![.]>()?;
    let (class, tokens) = name(input)?;
    let span = tokens.span();
    if input.peek(token::Bracket) {
        let flag = bracket(input)?;
        Ok(
            quote_spanned! {span=> .add_class(::core::convert::identity::<::core::primitive::bool>(#flag).then_some(#class)) },
        )
    } else {
        Ok(quote_spanned! {span=> .add_class(#class) })
    }
}
fn raw_global(key: &str) -> bool {
    matches!(key, "id" | "class" | "style" | "role" | "slot")
}
pub(super) fn raw(key: &str) -> bool {
    raw_global(key)
        || ["data-", "aria-", "hx-"].iter().any(|prefix| key.starts_with(prefix))
        || key
            .strip_prefix("on")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase()))
}
fn suggestion<'a>(name: &str, candidates: impl Iterator<Item = &'a String>) -> String {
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
pub(super) fn check_data(
    names: Option<&std::collections::BTreeSet<String>>,
    tokens: &TokenStream,
    key: &str,
) -> Result<()> {
    let Some(names) = names else { return Ok(()) };
    if cfg!(feature = "experimental-htmx") && key.starts_with("data-") && !names.contains(key) {
        let hint = suggestion(key, names.iter());
        return Err(Error::new_spanned(tokens, format!("unknown data attribute `{key}`{hint}")));
    }
    Ok(())
}

pub(super) fn element(
    kit: &mut Kit,
    input: ParseStream<'_>,
    tag: &str,
    name_tokens: &TokenStream,
) -> Result<TokenStream> {
    #[cfg(feature = "experimental-components")]
    if kit.resolve_element(tag)?.is_none() && suggestion(tag, kit.tag_names()).is_empty() {
        return local::element(kit, input, tag, name_tokens);
    }
    let (ty, allows_children, attrs) = element_header(kit, input, tag, name_tokens)?;
    let children = if input.peek(token::Brace) {
        children(kit, input, allows_children, tag)?
    } else {
        input.parse::<Token![;]>()?;
        TokenStream::new()
    };
    let span = name_tokens.span();
    let path = &kit.path;
    let methods = quote! { use #path::__SofiElement as _; };
    Ok(quote_spanned! {span=> ({ #methods #path::#ty::new() #attrs #children }) })
}
/// Without the feature, tells a far miss that local components are opt-in.
#[cfg(not(feature = "experimental-components"))]
fn unknown_hint(hint: &str) -> String {
    if hint.is_empty() {
        "; local components need the `experimental-components` feature".to_owned()
    } else {
        hint.to_owned()
    }
}
#[cfg(feature = "experimental-components")]
fn unknown_hint(hint: &str) -> String {
    hint.to_owned()
}
fn element_header(
    kit: &mut Kit,
    input: ParseStream<'_>,
    tag: &str,
    name_tokens: &TokenStream,
) -> Result<(Ident, bool, TokenStream)> {
    let Some(resolved @ (_, schema, _)) = kit.resolve_element(tag)? else {
        let hint = unknown_hint(&suggestion(tag, kit.tag_names()));
        return Err(Error::new_spanned(
            name_tokens,
            format!("unknown custom element `{tag}`{hint}"),
        ));
    };
    let mut shorthand_id = false;
    let attrs = std::iter::from_fn(|| {
        (!input.peek(token::Brace) && !input.peek(Token![;]))
            .then(|| attribute(input, resolved, tag, &mut shorthand_id))
    })
    .collect::<Result<TokenStream>>()?;
    Ok((schema.ty.clone(), schema.children, attrs))
}
fn children(
    kit: &mut Kit,
    input: ParseStream<'_>,
    allows_children: bool,
    tag: &str,
) -> Result<TokenStream> {
    let inner;
    braced!(inner in input);
    if inner.is_empty() {
        return Ok(TokenStream::new());
    }
    if !allows_children {
        return Err(inner.error(format!("`{tag}` has no slots for children")));
    }
    let body = parse::body(kit, &inner)?;
    Ok(quote! { .__sofi_children(::maud::html! { #body }) })
}
fn attribute(
    input: ParseStream<'_>,
    (globals, schema, data_attributes): Resolved<'_>,
    tag: &str,
    shorthand_id: &mut bool,
) -> Result<TokenStream> {
    if input.peek(Token![.]) {
        return class(input);
    }
    let is_id = input.peek(Token![#]);
    if is_id && core::mem::replace(shorthand_id, true) {
        return Err(input.error("duplicate shorthand id on custom element"));
    }
    if is_id {
        input.parse::<Token![#]>()?;
        let (id, tokens) = name(input)?;
        let span = tokens.span();
        return Ok(quote_spanned! {span=> .attr("id", #id) });
    }
    let (key, tokens) = name(input)?;
    let span = tokens.span();
    let has_value = input.parse::<Option<Token![=]>>()?.is_some();
    if !has_value && input.peek(Token![?]) && input.peek2(token::Bracket) {
        input.parse::<Token![?]>()?;
    }
    check_data(data_attributes, &tokens, &key)?;
    #[cfg(feature = "experimental-htmx")]
    if key == "hx-swap" {
        return raw_attribute(input, &tokens, &key, has_value);
    }
    let setter = schema.setter(globals, &key);
    if setter.is_none() && raw(&key) {
        return raw_attribute(input, &tokens, &key, has_value);
    }
    let parse::Attr { mut method, flag } = setter.cloned().ok_or_else(|| {
        let hint = suggestion(&key, schema.names(globals));
        Error::new_spanned(&tokens, format!("unknown attribute `{key}` on `{tag}`{hint}"))
    })?;
    method.set_span(span);
    if !has_value && !flag {
        return Err(Error::new_spanned(tokens, format!("attribute `{key}` requires a value")));
    }
    let arg = if input.peek(token::Bracket) {
        typed_bracket(input, has_value, flag)?
    } else if has_value {
        value(input)?
    } else {
        quote! { true }
    };
    Ok(quote! { .#method(#arg) })
}
fn raw_attribute(
    input: ParseStream<'_>,
    tokens: &TokenStream,
    key: &str,
    has_value: bool,
) -> Result<TokenStream> {
    // Match the generated builder's `is_name` guard, but report a static typo here.
    if !sofi_types::element::is_attribute_name(key) {
        return Err(Error::new_spanned(tokens, format!("invalid raw attribute name `{key}`")));
    }
    if !has_value && raw_global(key) {
        return Err(Error::new_spanned(tokens, format!("attribute `{key}` requires a value")));
    }
    #[cfg(feature = "experimental-htmx")]
    crate::htmx::validate(tokens, key, has_value)?;
    #[cfg(feature = "experimental-htmx")]
    if key == "hx-swap" {
        return crate::htmx::swap_setter(input, tokens, "__sofi_raw_optional");
    }
    let span = tokens.span();
    match (has_value, input.peek(token::Bracket)) {
        (true, false) => {
            let value = value(input)?;
            Ok(quote_spanned! {span=> .attr(#key,#value) })
        }
        (true, true) => {
            let value = bracket(input)?;
            Ok(quote_spanned! {span=> .__sofi_raw_optional(#key,#value) })
        }
        (false, true) => {
            let flag = bracket(input)?;
            Ok(quote_spanned! {span=> .__sofi_raw_flag(#key,#flag) })
        }
        (false, false) => Ok(quote_spanned! {span=> .__sofi_raw_flag(#key,true) }),
    }
}
fn typed_bracket(input: ParseStream<'_>, has_value: bool, flag: bool) -> Result<TokenStream> {
    let expr = bracket(input)?;
    let span = expr.span();
    Ok(if !has_value {
        quote_spanned! {span=> ::core::convert::identity::<::core::primitive::bool>(#expr) }
    } else if flag {
        // Legacy `disabled=[bool]` also accepts `Option<bool>`.
        quote! { #expr }
    } else {
        quote_spanned! {span=> ::core::convert::identity::<::core::option::Option<_>>(#expr) }
    })
}
pub(super) fn value(input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) {
        let buf = Ident::new("__sofi_attr", proc_macro2::Span::mixed_site());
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
