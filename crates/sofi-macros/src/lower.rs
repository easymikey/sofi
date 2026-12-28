//! Resolve a tag once, then emit the constructor, attributes and slot in source order.
use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, quote, quote_spanned};
use syn::{Error, Result, Token, braced, parse::ParseStream, spanned::Spanned, token};

use crate::{
    attribute, local, parse,
    schema::{self, Kit, ParentSlots},
};

pub(crate) enum Target<'a> {
    Generated { tag: &'a str, schema: schema::Element<'a> },
    Local(TokenStream),
}

fn resolve<'a>(kit: &'a Kit, name: &'a attribute::Name) -> Result<Target<'a>> {
    let attribute::Name { text: tag, tokens } = name;
    if let Some(schema) = kit.element(tag)? {
        return Ok(Target::Generated { tag, schema });
    }
    // A close schema name like `ui-button` must not shadow a local `kit-*`, `*-kit-*`, `*-ui-*`, or configured `<local>-*` tag.
    let local_prefix = local::is_local_tag(tag, kit.local_prefix.as_deref());
    let candidates = kit.tag_names().filter(|candidate| {
        !local_prefix || local::is_local_tag(candidate, kit.local_prefix.as_deref())
    });
    let hint = attribute::suggestion(tag, candidates);
    if hint.is_empty() {
        return local::constructor(tag, tokens.span(), kit.local_prefix.as_deref())
            .map(Target::Local);
    }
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
        Target::Local(constructor) => {
            quote_spanned! {span=> (::maud::Render::render(&#constructor #setters)) }
        }
    }
}

fn children(
    target: &Target<'_>,
    markup: &mut parse::Markup<'_>,
    input: ParseStream<'_>,
) -> Result<TokenStream> {
    if input.parse::<Option<Token![;]>>()?.is_some() {
        return Ok(TokenStream::new());
    }
    let inner;
    let brace = braced!(inner in input);
    let (method, parent) = match target {
        _ if inner.is_empty() => return Ok(TokenStream::new()),
        Target::Generated { tag, schema }
            if schema.children == schema::ChildrenPolicy::Disallowed =>
        {
            return Err(inner.error(format!("`{tag}` has no slots for children")));
        }
        Target::Generated { tag, schema } => {
            (quote!(__sofi_children), Some(ParentSlots { tag, names: schema.slots }))
        }
        Target::Local(_) => (quote!(children), None),
    };
    let body = parse::body(markup.kit, parent, &inner, markup.hints)?;
    Ok(quote_spanned! {brace.span.join()=> .#method(::maud::html! { #body }) })
}

pub(crate) fn element(
    markup: &mut parse::Markup<'_>,
    input: ParseStream<'_>,
    tag: &attribute::Name,
) -> Result<TokenStream> {
    let target = resolve(markup.kit, tag)?;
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
    .map(|check| check.and_then(|()| attribute::lower(&target, markup, input)));
    let mut setters = attrs.collect::<Result<TokenStream>>()?;
    children(&target, markup, input)?.to_tokens(&mut setters);
    Ok(render(&target, markup.kit, tag.tokens.span(), &setters))
}
