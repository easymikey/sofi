//! Resolve a tag once, then emit the constructor, attributes and slot in source order.
use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{Error, Ident, Result, Token, braced, parse::ParseStream, spanned::Spanned, token};

use crate::{
    attribute, local, parse,
    schema::{self, Kit, ParentSlots},
};

pub(crate) enum Target<'a> {
    Generated { tag: &'a str, schema: schema::Element<'a>, forwarded: Option<TokenStream> },
    Local { constructor: TokenStream, global_attrs: bool },
}

fn resolve<'a>(kit: &'a Kit<'_>, name: &'a attribute::Name) -> Result<Target<'a>> {
    let attribute::Name { text: tag, tokens } = name;
    if let Some(schema) = kit.element(tag)? {
        return Ok(Target::Generated { tag, schema, forwarded: None });
    }
    let prefix = tag.split_once('-').map(|(head, _)| head);
    let same_prefix = kit
        .tag_names()
        .filter(|candidate| candidate.split_once('-').map(|(head, _)| head) == prefix);
    let hint = attribute::suggestion(tag, same_prefix);
    if !hint.is_empty() {
        return Err(Error::new_spanned(tokens, format!("unknown custom element `{tag}`{hint}")));
    }
    Ok(Target::Local { constructor: local::constructor(name)?, global_attrs: false })
}

fn generated_value(
    kit: &Kit<'_>,
    builder: &Ident,
    setters: &TokenStream,
    forwarded: Option<&TokenStream>,
) -> TokenStream {
    let (path, runtime) = (&kit.path, &kit.runtime);
    let forward = forwarded.is_some().then(|| {
        quote_spanned! {Span::mixed_site()=>
            .__sofi_attrs(
                __sofi_attrs.__sofi_raw_str(),
                __sofi_attrs.__sofi_class(),
                __sofi_attrs.__sofi_style(),
            )
        }
    });
    let binding = forwarded.map(|expr| {
        quote_spanned! {Span::mixed_site()=>
            let __sofi_source = &(#expr);
            let __sofi_attrs: &#runtime::components::Attrs = __sofi_source;
        }
    });
    quote!({
        use #path::__SofiElement as _;
        #binding
        #path::#builder::new() #setters #forward
    })
}

fn generated(
    kit: &Kit<'_>,
    builder: &Ident,
    value: &TokenStream,
    body: Option<&TokenStream>,
) -> TokenStream {
    let (path, runtime) = (&kit.path, &kit.runtime);
    let Some(body) = body else { return quote!((#value)) };
    // Keep the body in the enclosing Maud scope so control flow and the writer are shared.
    quote_spanned! {Span::mixed_site()=> {
        @let __sofi_el = #value;
        (#runtime::components::render_fn(|out| #path::__SofiElement::__sofi_append_open(&__sofi_el, out)))
        #body
        (#runtime::components::render_fn(<#path::#builder as #path::__SofiElement>::__sofi_append_close))
    } }
}

fn children(
    target: &Target<'_>,
    markup: &mut parse::Markup<'_>,
    input: ParseStream<'_>,
) -> Result<Option<TokenStream>> {
    if input.parse::<Option<Token![;]>>()?.is_some() {
        return Ok(None);
    }
    let inner;
    let brace = braced!(inner in input);
    let parent = match target {
        _ if inner.is_empty() => return Ok(None),
        Target::Generated { tag, schema, .. }
            if schema.children == schema::ChildrenPolicy::Disallowed =>
        {
            return Err(inner.error(format!("`{tag}` has no slots for children")));
        }
        Target::Generated { tag, schema, .. } => Some(ParentSlots { tag, names: schema.slots }),
        Target::Local { .. } => None,
    };
    let body = parse::body(markup.kit, parent, &inner, markup.hints)?;
    let span = brace.span.join();
    Ok(Some(match target {
        Target::Generated { .. } => body,
        Target::Local { .. } => {
            local::children(&markup.kit.runtime, span, &quote!(::maud::html! { #body }))
        }
    }))
}

pub(crate) fn element(
    markup: &mut parse::Markup<'_>,
    input: ParseStream<'_>,
    tag: &attribute::Name,
) -> Result<TokenStream> {
    let mut target = resolve(markup.kit, tag)?;
    if let Target::Local { constructor, .. } = &target {
        crate::completion::local_tag(markup, tag);
        crate::completion::local_builder(markup, constructor);
    }
    let attrs = std::iter::from_fn(|| {
        (!input.is_empty() && !input.peek(token::Brace) && !input.peek(Token![;]))
            .then(|| input.peek(Token![#]))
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
    .map(|check| check.and_then(|()| attribute::lower(&mut target, markup, input)));
    let setters = attrs.collect::<Result<TokenStream>>()?;
    // Keep the expression context even before the author types the tag terminator.
    if input.is_empty()
        && let Target::Local { constructor, .. } = &target
    {
        crate::completion::local_builder(markup, &quote!(#constructor #setters));
    }
    let body = children(&target, markup, input)?;
    Ok(match target {
        Target::Generated { schema, forwarded, .. } => {
            let value = generated_value(markup.kit, schema.builder, &setters, forwarded.as_ref());
            generated(markup.kit, schema.builder, &value, body.as_ref())
        }
        Target::Local { constructor, global_attrs } => {
            let runtime = &markup.kit.runtime;
            let fallback =
                global_attrs.then(|| quote!(use #runtime::components::GlobalAttrsFallback as _;));
            let methods = quote! { use #runtime::components::IntoRender as _; #fallback };
            // A lazy component may borrow its class until the splice finishes writing.
            let class = Ident::new("__sofi_class", Span::mixed_site());
            quote_spanned! {tag.tokens.span()=> {
                @let mut #class = ::std::string::String::new();
                ({ #methods #constructor #setters #body .__sofi_into_render(&mut #class) })
            } }
        }
    })
}
