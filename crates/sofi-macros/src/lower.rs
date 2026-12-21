//! Resolve a tag once, then emit the constructor, attributes and slot in source order.
use crate::{
    attribute, parse,
    schema::{Kit, Resolved},
};
use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{Error, Result, Token, braced, parse::ParseStream, spanned::Spanned, token};

pub(crate) enum Target<'a> {
    Generated {
        tag: &'a str,
        schema: Resolved<'a>,
    },
    #[cfg(feature = "experimental-components")]
    Local(TokenStream),
}

fn resolve<'a>(kit: &'a Kit, tag: &'a str, tokens: &TokenStream) -> Result<Target<'a>> {
    match kit.resolve_element(tag)? {
        Some(schema) => Ok(Target::Generated { tag, schema }),
        None => unknown(kit, tag, tokens),
    }
}

fn unknown<'a>(kit: &Kit, tag: &str, tokens: &TokenStream) -> Result<Target<'a>> {
    let hint = attribute::suggestion(tag, kit.tag_names());
    #[cfg(feature = "experimental-components")]
    if hint.is_empty() {
        return crate::local::constructor(tag, tokens).map(Target::Local);
    }
    #[cfg(not(feature = "experimental-components"))]
    let hint = match hint.as_str() {
        "" => "; local components need the `experimental-components` feature",
        text => text,
    };
    Err(Error::new_spanned(tokens, format!("unknown custom element `{tag}`{hint}")))
}

fn render(target: &Target<'_>, kit: &Kit, span: Span, setters: &TokenStream) -> TokenStream {
    match target {
        Target::Generated { schema, .. } => {
            let path = &kit.path;
            let ty = schema.ty;
            let methods = quote! { use #path::__SofiElement as _; };
            quote_spanned! {span=> ({ #methods #path::#ty::new() #setters }) }
        }
        #[cfg(feature = "experimental-components")]
        Target::Local(constructor) => {
            quote_spanned! {span=> (::maud::Render::render(&#constructor #setters)) }
        }
    }
}

fn children(target: &Target<'_>, kit: &Kit, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.parse::<Option<Token![;]>>()?.is_some() {
        return Ok(TokenStream::new());
    }
    let inner;
    braced!(inner in input);
    let method = match target {
        _ if inner.is_empty() => return Ok(TokenStream::new()),
        Target::Generated { tag, schema } if !schema.children => {
            return Err(inner.error(format!("`{tag}` has no slots for children")));
        }
        Target::Generated { .. } => quote!(__sofi_children),
        #[cfg(feature = "experimental-components")]
        Target::Local(_) => quote!(children),
    };
    let body = parse::body(kit, &inner)?;
    Ok(quote! { .#method(::maud::html! { #body }) })
}

pub(crate) fn element(
    kit: &Kit,
    input: ParseStream<'_>,
    tag: &str,
    tokens: &TokenStream,
) -> Result<TokenStream> {
    let target = resolve(kit, tag, tokens)?;
    let attrs = std::iter::from_fn(|| {
        (!input.peek(token::Brace) && !input.peek(Token![;])).then(|| input.peek(Token![#]))
    })
    .scan(false, |seen, id| {
        let duplicate = *seen && id;
        *seen |= id;
        Some(
            (!duplicate)
                .then_some(())
                .ok_or_else(|| input.error("duplicate shorthand id on custom element")),
        )
    })
    .map(|check| check.and_then(|()| attribute::lower(&target, kit, input)));
    let slot = std::iter::once_with(|| children(&target, kit, input));
    let setters = attrs.chain(slot).collect::<Result<TokenStream>>()?;
    Ok(render(&target, kit, tokens.span(), &setters))
}
