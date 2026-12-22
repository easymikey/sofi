//! Resolve a tag once, then emit the constructor, attributes and slot in source order.
use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{Error, Result, Token, braced, parse::ParseStream, spanned::Spanned, token};

#[cfg(feature = "experimental-components")]
use crate::local;
use crate::{
    attribute, parse,
    schema::{self, Kit, ParentSlots},
};

pub(crate) enum Target<'a> {
    Generated {
        tag: &'a str,
        schema: schema::Element<'a>,
    },
    #[cfg(feature = "experimental-components")]
    Local(TokenStream),
}

fn resolve<'a>(kit: &'a Kit, name: &'a attribute::Name) -> Result<Target<'a>> {
    let attribute::Name { text: tag, tokens } = name;
    if let Some(schema) = kit.element(tag)? {
        return Ok(Target::Generated { tag, schema });
    }
    let hint = attribute::suggestion(tag, kit.tag_names());
    #[cfg(feature = "experimental-components")]
    if hint.is_empty() {
        return local::constructor(tag, tokens.span()).map(Target::Local);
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
            let builder = schema.builder;
            let methods = quote! { use #path::__SofiElement as _; };
            quote_spanned! {span=> ({ #methods #path::#builder::new() #setters }) }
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
    let (method, parent) = match target {
        _ if inner.is_empty() => return Ok(TokenStream::new()),
        Target::Generated { tag, schema } if !schema.children => {
            return Err(inner.error(format!("`{tag}` has no slots for children")));
        }
        Target::Generated { tag, schema } => {
            (quote!(__sofi_children), Some(ParentSlots { tag, names: schema.slots }))
        }
        #[cfg(feature = "experimental-components")]
        Target::Local(_) => (quote!(children), None),
    };
    let body = parse::body(kit, parent, &inner)?;
    Ok(quote! { .#method(::maud::html! { #body }) })
}

pub(crate) fn element(
    kit: &Kit,
    parent: Option<ParentSlots<'_>>,
    input: ParseStream<'_>,
    tag: &attribute::Name,
) -> Result<TokenStream> {
    let target = resolve(kit, tag)?;
    let attrs = std::iter::from_fn(|| {
        (!input.peek(token::Brace) && !input.peek(Token![;])).then(|| input.peek(Token![#]))
    })
    .scan(false, |seen_id, is_id| {
        let duplicate = *seen_id && is_id;
        *seen_id |= is_id;
        Some(
            (!duplicate)
                .then_some(())
                .ok_or_else(|| input.error("duplicate shorthand id on custom element")),
        )
    })
    .map(|check| check.and_then(|()| attribute::lower(&target, parent, kit, input)));
    let slot = std::iter::once_with(|| children(&target, kit, input));
    let setters = attrs.chain(slot).collect::<Result<TokenStream>>()?;
    Ok(render(&target, kit, tag.tokens.span(), &setters))
}
