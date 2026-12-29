//! Lower forwarded opening tags to Maud splices. Only validated names and delimiters
//! are trusted HTML; Maud still escapes the values and writes the child nodes.
use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{ToTokens, quote, quote_spanned};
use syn::{
    Error, Ident, Lit, LitStr, Result, Token, ext::IdentExt, parse::ParseStream, parse::Parser,
    token,
};

use crate::{
    attribute::{self, Name},
    parse::{Context, block, directive, node},
    schema::sequence,
};

fn raw(html: &str) -> TokenStream {
    if crate::MAUD_028 {
        quote!((::maud::Html::from_already_escaped_const(#html)))
    } else {
        quote!((::maud::PreEscaped(#html)))
    }
}

fn checked_name(input: ParseStream<'_>) -> Result<String> {
    let name = input.parse::<Name>()?;
    if !sofi_types::element::is_attribute_name(&name.text) {
        return Err(Error::new_spanned(name.tokens, "invalid HTML name"));
    }
    // Maud escapes names as well as values. The name guard already excludes
    // the other HTML delimiters, but quoted attribute names can contain `&`.
    Ok(name.text.replace('&', "&amp;"))
}

struct Attribute {
    name: String,
    value: Value,
}

enum Value {
    Flag(Option<syn::Expr>),
    Markup(TokenStream),
    Conditional(TokenStream, syn::Expr),
    Optional(TokenStream),
}

fn markup(input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) {
        return directive(&mut Context::NativeAttribute, input);
    }
    if input.peek(Lit) || input.peek(token::Brace) || input.peek(token::Paren) {
        return Ok(input.parse::<TokenTree>()?.into_token_stream());
    }
    Err(input.error("expected a Maud attribute value"))
}

fn shorthand(input: ParseStream<'_>) -> Result<Attribute> {
    let class = input.peek(Token![.]);
    input.parse::<TokenTree>()?;
    let value = if input.peek(Ident::peek_any) || input.peek(Lit) {
        let text = input.parse::<Name>()?.text;
        quote!(#text)
    } else {
        markup(input)?
    };
    let value = if class && input.peek(token::Bracket) {
        Value::Conditional(value, attribute::bracket(input)?)
    } else {
        Value::Markup(value)
    };
    Ok(Attribute { name: if class { "class" } else { "id" }.to_owned(), value })
}

fn attribute(input: ParseStream<'_>) -> Result<Attribute> {
    if input.peek(Token![.]) || input.peek(Token![#]) {
        return shorthand(input);
    }
    let name = checked_name(input)?;
    input.parse::<Option<Token![?]>>()?;
    let assigned = input.parse::<Option<Token![=]>>()?.is_some();
    let value = match (assigned, input.peek(token::Bracket)) {
        (true, true) => Value::Optional(attribute::bracket(input)?.into_token_stream()),
        (true, false) => Value::Markup(markup(input)?),
        (false, true) => Value::Flag(Some(attribute::bracket(input)?)),
        (false, false) => Value::Flag(None),
    };
    Ok(Attribute { name, value })
}

impl Value {
    fn write(&self, before: &TokenStream, after: &TokenStream) -> TokenStream {
        match self {
            Self::Markup(markup) => quote!(#before #markup #after),
            Self::Conditional(markup, test) => quote!(@if #test { #before #markup #after }),
            Self::Optional(expr) => quote_spanned! {Span::mixed_site()=>
                @if let ::core::option::Option::Some(__sofi_value) = (#expr) {
                    #before (__sofi_value) #after
                }
            },
            Self::Flag(Some(test)) => quote!(@if #test { #before #after }),
            Self::Flag(None) => quote!(#before #after),
        }
    }
}

fn joined(attrs: &[Attribute], name: &str, separator: &str, extra: TokenStream) -> TokenStream {
    let start = raw(&format!(" {name}=\""));
    let end = raw("\"");
    let before = quote_spanned! {Span::mixed_site()=>
        @if __sofi_written { #separator } @else { #start }
        @let () = { __sofi_written = true; };
    };
    let values = attrs.iter().filter(|a| a.name.eq_ignore_ascii_case(name)).map(|a| &a.value);
    let extra = Value::Optional(extra);
    let parts = values.chain([&extra]).map(|value| value.write(&before, &TokenStream::new()));
    quote_spanned! {Span::mixed_site()=> {
        @let mut __sofi_written = false;
        #(#parts)*
        @if __sofi_written { #end }
    }}
}

fn emit(
    attr: &Attribute,
    class: &mut Option<TokenStream>,
    style: &mut Option<TokenStream>,
) -> Option<TokenStream> {
    let name = &attr.name;
    if name.eq_ignore_ascii_case("class") {
        class.take()
    } else if name.eq_ignore_ascii_case("style") {
        style.take()
    } else {
        Some(named(attr))
    }
}

fn named(attr: &Attribute) -> TokenStream {
    let name = &attr.name;
    if matches!(attr.value, Value::Flag(_)) {
        attr.value.write(&raw(&format!(" {name}")), &TokenStream::new())
    } else {
        attr.value.write(&raw(&format!(" {name}=\"")), &raw("\""))
    }
}

fn attributes(attrs: &[Attribute]) -> TokenStream {
    let source = Ident::new("__sofi_attrs", Span::mixed_site());
    let mut class = Some(joined(attrs, "class", " ", quote!(#source.__sofi_class())));
    let mut style = Some(joined(attrs, "style", "; ", quote!(#source.__sofi_style())));
    let output: TokenStream =
        attrs.iter().filter_map(|attr| emit(attr, &mut class, &mut style)).collect();
    quote!(#output #class #style)
}

pub(in crate::parse) fn element(
    tag: &TokenStream,
    attrs: TokenStream,
    end: &TokenStream,
    binding: &TokenStream,
) -> Result<TokenStream> {
    let tag = if tag.is_empty() { "div".to_owned() } else { checked_name.parse2(tag.clone())? };
    let start = raw(&format!("<{tag}"));
    let open = raw(">");
    let parsed: Vec<_> =
        (|input: ParseStream<'_>| sequence(input, || attribute(input))).parse2(attrs)?;
    let rendered = attributes(&parsed);
    let body = if end.is_empty() || syn::parse2::<Token![;]>(end.clone()).is_ok() {
        TokenStream::new()
    } else {
        let close = raw(&format!("</{tag}>"));
        quote!(#end #close)
    };
    Ok(quote_spanned! {Span::mixed_site()=> {
        #binding
        #start (__sofi_attrs.__sofi_other()) #rendered #open
        #body
    }})
}

// Maud 0.27's html! always allocates its own String. Translate the checked Maud
// nodes to writes instead, sharing directive parsing and Maud's splice dispatch.
pub(in crate::parse) fn lazy(runtime: &Ident, body: TokenStream) -> Result<TokenStream> {
    let writer = Ident::new("__maud_writer", Span::mixed_site());
    let statements = stream(&writer, body)?;
    Ok(quote! {
        #runtime::components::render_fn(move |#writer: &mut ::std::string::String| {
            #statements
        })
    })
}

fn stream(writer: &Ident, body: TokenStream) -> Result<TokenStream> {
    let mut context = Context::Stream(writer);
    (|input: ParseStream<'_>| sequence(input, || node(&mut context, input))).parse2(body)
}

pub(in crate::parse) fn stream_node(writer: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(token::Paren) || input.peek(LitStr) {
        let value = input.parse::<TokenTree>()?;
        return Ok(quote!(::maud::macro_private::render_to!(&#value, #writer);));
    }
    if input.peek(Lit) {
        return Err(input.error("expected double-quoted text or a splice `(expr)`"));
    }
    if input.parse::<Option<Token![;]>>()?.is_some() {
        return Ok(TokenStream::new());
    }
    let tag = if input.peek(Token![.]) || input.peek(Token![#]) {
        "div".to_owned()
    } else {
        checked_name(input)?
    };
    let open = format!("<{tag}");
    let attrs = stream(writer, native_attributes(input)?)?;
    let body = if input.peek(token::Brace) {
        let body = block(&mut Context::Stream(writer), input)?;
        let close = format!("</{tag}>");
        quote!(#body #writer.push_str(#close);)
    } else {
        input.parse::<Token![;]>()?;
        TokenStream::new()
    };
    Ok(quote!(#writer.push_str(#open); #attrs #writer.push_str(">"); #body))
}

#[derive(Default)]
struct NativeAttrs {
    fixed: TokenStream,
    toggled: TokenStream,
    id: Option<TokenStream>,
    other: TokenStream,
}

fn native_attributes(input: ParseStream<'_>) -> Result<TokenStream> {
    let mut attrs = NativeAttrs::default();
    while !input.is_empty() && !input.peek(Token![;]) && !input.peek(token::Brace) {
        native_attr(&mut attrs, input)?;
    }
    let NativeAttrs { fixed, toggled, id, other } = attrs;
    if fixed.is_empty() && toggled.is_empty() {
        return Ok(quote!(#id #other));
    }
    let start = raw(" class=\"");
    let end = raw("\"");
    Ok(quote!(#start #fixed #toggled #end #id #other))
}

fn native_attr(attrs: &mut NativeAttrs, input: ParseStream<'_>) -> Result<()> {
    if input.peek(Token![.]) {
        native_class(attrs, &shorthand(input)?.value);
    } else if input.peek(Token![#]) && attrs.id.is_some() {
        return Err(input.error("duplicate shorthand id on element"));
    } else if input.peek(Token![#]) {
        attrs.id = Some(named(&shorthand(input)?));
    } else {
        named(&attribute(input)?).to_tokens(&mut attrs.other);
    }
    Ok(())
}

// Maud emits unconditional shorthands first, retaining source-index separators.
fn native_class(attrs: &mut NativeAttrs, value: &Value) {
    let before = if attrs.fixed.is_empty() && attrs.toggled.is_empty() {
        TokenStream::new()
    } else {
        quote!(" ")
    };
    let dest =
        if matches!(value, Value::Conditional(..)) { &mut attrs.toggled } else { &mut attrs.fixed };
    value.write(&before, &TokenStream::new()).to_tokens(dest);
}
