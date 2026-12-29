//! Walk markup positions only; syn consumes Rust headers and match patterns.
mod inline;

use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote};
use syn::{
    Expr, Ident, Lit, LitStr, Pat, Result, Stmt, Token, braced,
    ext::IdentExt,
    parse::{ParseStream, Parser},
    token,
};

#[cfg(feature = "htmx")]
use crate::htmx;
use crate::{
    attribute, completion, lower,
    schema::{self, Kit, ParentSlots, sequence},
};

pub(crate) fn expand(tokens: TokenStream) -> TokenStream {
    // Collect paths outside the parser so even an error in a nested buffer keeps them.
    let mut hints = TokenStream::new();
    let parser = |input: ParseStream<'_>| {
        let kit = schema::parse(input)?;
        template(&kit, input, &mut hints)
    };
    let render = parser.parse2(tokens).unwrap_or_else(syn::Error::into_compile_error);
    if hints.is_empty() {
        return render;
    }
    // These are completion contexts, never validation of open-ended HTML names.
    quote! {{ #[cfg(any())] { #hints } #render }}
}

syn::custom_keyword!(__sofi_lazy);

pub(crate) fn template(
    kit: &Kit<'_>,
    input: ParseStream<'_>,
    hints: &mut TokenStream,
) -> Result<TokenStream> {
    let lazy = input.peek(Token![@]) && input.peek2(__sofi_lazy);
    if lazy {
        input.parse::<Token![@]>()?;
        input.parse::<__sofi_lazy>()?;
    }
    let body = body(kit, None, input, hints)?;
    if !lazy {
        return Ok(quote!(::maud::html! { #body }));
    }
    if crate::MAUD_028 {
        return Ok(quote!(::maud::html_lazy! { #body }));
    }
    inline::lazy(&kit.runtime, body)
}

pub(crate) fn body(
    kit: &Kit<'_>,
    parent: Option<ParentSlots<'_>>,
    input: ParseStream<'_>,
    hints: &mut TokenStream,
) -> Result<TokenStream> {
    let mut context = Context::Markup(Markup { kit, parent, hints });
    sequence(input, || node(&mut context, input))
}

pub(crate) struct Markup<'a> {
    pub kit: &'a Kit<'a>,
    pub parent: Option<ParentSlots<'a>>,
    pub hints: &'a mut TokenStream,
}

enum Context<'a> {
    Markup(Markup<'a>),
    NativeAttribute,
    BuilderAttribute(&'a Ident),
    Stream(&'a Ident),
}

fn block(context: &mut Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let inner;
    braced!(inner in input);
    let markup: TokenStream = sequence(&inner, || node(context, &inner))?;
    Ok(quote! { { #markup } })
}
fn node(context: &mut Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Token![@]) {
        return directive(context, input);
    }
    if !matches!(context, Context::NativeAttribute) && input.peek(token::Brace) {
        return block(context, input);
    }
    match context {
        Context::Markup(markup) => markup_node(markup, input),
        Context::BuilderAttribute(buf) => attr_value(buf, input),
        Context::NativeAttribute => Ok(input.parse::<TokenTree>()?.into_token_stream()),
        Context::Stream(buf) => inline::stream_node(buf, input),
    }
}
fn markup_node(markup: &mut Markup<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(Ident::peek_any) {
        return named_element(markup, input);
    }
    if input.peek(Token![.]) || input.peek(Token![#]) {
        return native_element(markup, input, &TokenStream::new(), None);
    }
    Ok(input.parse::<TokenTree>()?.into_token_stream())
}
fn named_element(markup: &mut Markup<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let tag = attribute::Name::markup(input)?;
    let custom = tag.text.contains('-') && tag.text.parse::<sofi_types::element::TagName>().is_ok();
    if !custom {
        let element = completion::complete_native_tag(markup, &tag);
        check_html_name(&tag, HtmlName::Tag)?;
        return native_element(markup, input, &tag.tokens, element.as_ref());
    }
    if markup.kit.scope == schema::SchemaScope::Bound {
        completion::complete_custom_tag(markup, &tag);
    }
    lower::element(markup, input, &tag)
}
#[derive(Clone, Copy)]
enum HtmlName {
    Tag,
    Attribute,
}

// Native Maud is open-ended (including SVG, MathML and custom attributes).
// Diagnose specific misspellings rather than matching every name by distance.
fn check_html_name(name: &attribute::Name, kind: HtmlName) -> Result<()> {
    let key = name.text.as_str();
    let replacement = match (kind, key) {
        (HtmlName::Tag, "hmtl" | "htlm" | "htmll") => "html",
        (HtmlName::Tag, "dvi" | "diiv" | "divv") => "div",
        (HtmlName::Tag, "sapn" | "spna" | "spann") => "span",
        (HtmlName::Tag, "buton" | "buttn" | "butotn" | "botton" | "buttom" | "buttton") => "button",
        (HtmlName::Tag, "inpt" | "imput" | "ipnut" | "intput" | "inptu" | "inutp" | "inut") => {
            "input"
        }
        (HtmlName::Tag, "lable" | "labl") => "label",
        (HtmlName::Tag, "fomr" | "from") => "form",
        (HtmlName::Tag, "slect" | "selct" | "seletc") => "select",
        (HtmlName::Tag, "optoin" | "opiton") => "option",
        (HtmlName::Tag, "textara" | "textaera") => "textarea",
        (HtmlName::Tag, "tabel" | "talbe") => "table",
        (HtmlName::Tag, "scirpt" | "scritp" | "sript") => "script",
        (HtmlName::Tag, "haed" | "heda") => "head",
        (HtmlName::Tag, "boby" | "bdoy") => "body",
        (HtmlName::Attribute, "clas" | "clss" | "calss" | "classs" | "cllas" | "className") => {
            "class"
        }
        (HtmlName::Attribute, "herf" | "hfer" | "hreff" | "hreef") => "href",
        (HtmlName::Attribute, "scr" | "srrc") => "src",
        (HtmlName::Attribute, "tyep" | "tpye" | "typpe") => "type",
        (HtmlName::Attribute, "stlye" | "sytle") => "style",
        (HtmlName::Attribute, "tilte" | "titel") => "title",
        (HtmlName::Attribute, "vaule" | "valeu") => "value",
        (HtmlName::Attribute, "disbaled" | "disabeld" | "diasbled" | "disbled") => "disabled",
        (HtmlName::Attribute, "cheked" | "checkd" | "chekced") => "checked",
        (HtmlName::Attribute, "placehoder" | "palceholder" | "placholder") => "placeholder",
        (HtmlName::Attribute, "requried" | "requred") => "required",
        (HtmlName::Attribute, "widht" | "wdith") => "width",
        (HtmlName::Attribute, "heigth" | "hieght") => "height",
        (HtmlName::Attribute, "taget" | "traget") => "target",
        _ => return Ok(()),
    };
    let kind = match kind {
        HtmlName::Tag => "tag",
        HtmlName::Attribute => "attribute",
    };
    Err(syn::Error::new_spanned(
        &name.tokens,
        format!("unknown HTML {kind} `{key}`; did you mean `{replacement}`?"),
    ))
}
fn native_element(
    markup: &mut Markup<'_>,
    input: ParseStream<'_>,
    tag: &TokenStream,
    element: Option<&Ident>,
) -> Result<TokenStream> {
    let mut forwarded = None;
    let attrs: TokenStream = std::iter::from_fn(|| {
        (!input.is_empty() && !input.peek(Token![;]) && !input.peek(token::Brace))
            .then(|| native_attr(markup, input, element, &mut forwarded))
    })
    .collect::<Result<_>>()?;
    let end = if input.peek(token::Brace) {
        block(
            &mut Context::Markup(Markup { kit: markup.kit, parent: None, hints: markup.hints }),
            input,
        )?
    } else {
        input.parse::<Option<Token![;]>>()?.into_token_stream()
    };
    let Some(expr) = forwarded else { return Ok(quote! { #tag #attrs #end }) };
    let runtime = &markup.kit.runtime;
    let binding = quote::quote_spanned! {proc_macro2::Span::mixed_site()=>
        @let __sofi_source = &(#expr);
        @let __sofi_attrs: &#runtime::components::Attrs = __sofi_source;
    };
    inline::element(tag, attrs, &end, &binding)
}
fn native_attr(
    markup: &mut Markup<'_>,
    input: ParseStream<'_>,
    element: Option<&Ident>,
    forwarded: &mut Option<TokenStream>,
) -> Result<TokenStream> {
    if input.peek(Ident::peek_any) || input.peek(LitStr) {
        return checked_native_attribute(markup, input, element, forwarded);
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
    let value = node(&mut Context::NativeAttribute, input)?;
    Ok(quote! { #first #value })
}
fn checked_native_attribute(
    markup: &mut Markup<'_>,
    input: ParseStream<'_>,
    element: Option<&Ident>,
    forwarded: &mut Option<TokenStream>,
) -> Result<TokenStream> {
    let quoted = input.peek(LitStr);
    let name = attribute::Name::markup(input)?;
    let forwards =
        !quoted && name.text == "attrs" && input.peek(Token![=]) && input.peek2(token::Paren);
    if forwards && forwarded.is_some() {
        return Err(syn::Error::new_spanned(name.tokens, "duplicate `attrs` on this element"));
    }
    if forwards {
        input.parse::<Token![=]>()?;
        *forwarded = Some(attribute::expression(input)?);
        return Ok(TokenStream::new());
    }
    if !quoted {
        completion::complete_native_attr(markup, element, &name);
        check_html_name(&name, HtmlName::Attribute)?;
        #[cfg(feature = "htmx")]
        htmx::check_prefix(markup.kit, &name.text, &name.tokens)?;
    }
    #[cfg(feature = "htmx")]
    if let Some(swap) = htmx::attribute(markup.kit, input, &name, None)? {
        let tokens = name.tokens;
        return Ok(quote! { #tokens #swap });
    }
    let attribute::Name { text: key, tokens } = name;
    if key == "style"
        && let Some(style) = try_native_style(input)?
    {
        return Ok(quote! { #tokens = (#style) });
    }
    if key == "slot" && markup.parent.is_some() && input.peek(Token![=]) {
        return native_slot(markup.parent, &tokens, input);
    }
    Ok(tokens)
}
fn try_native_style(input: ParseStream<'_>) -> Result<Option<TokenStream>> {
    use syn::parse::discouraged::Speculative;

    if !input.peek(Token![=]) || !input.peek2(token::Brace) {
        return Ok(None);
    }
    let ahead = input.fork();
    ahead.parse::<Token![=]>()?;
    let body;
    braced!(body in ahead);
    // Leave Maud text, splices, directives and nested blocks intact. A colon
    // after a splice or literal still signals an invalid CSS property name.
    let markup = body.peek(Lit)
        || body.peek(token::Paren)
        || body.peek(Token![@])
        || body.peek(token::Brace);
    if markup && !body.peek2(Token![:]) {
        return Ok(None);
    }
    let style = attribute::style_body(&body)?;
    input.advance_to(&ahead);
    Ok(Some(style))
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
fn directive(context: &mut Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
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
fn marker(context: &Context<'_>, input: ParseStream<'_>) -> Result<Option<Token![@]>> {
    let at = input.parse::<Token![@]>()?;
    // Native Maud keeps `@`; builder values lower to ordinary Rust statements.
    Ok(match context {
        Context::Markup(_) | Context::NativeAttribute => Some(at),
        Context::BuilderAttribute(_) | Context::Stream(_) => None,
    })
}
fn branch(
    context: &mut Context<'_>,
    input: ParseStream<'_>,
    at: Option<&Token![@]>,
) -> Result<TokenStream> {
    let otherwise = input.parse::<Option<Token![else]>>()?;
    let is_match = input.peek(Token![match]);
    let header =
        (otherwise.is_none() || input.peek(Token![if])).then(|| header(input)).transpose()?;
    let body = match context {
        Context::NativeAttribute => input.parse::<TokenTree>()?.into_token_stream(),
        Context::Markup(_) | Context::BuilderAttribute(_) | Context::Stream(_) if is_match => {
            match_body(context, input)?
        }
        Context::Markup(_) | Context::BuilderAttribute(_) | Context::Stream(_) => {
            block(context, input)?
        }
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
fn match_body(context: &mut Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let arms;
    braced!(arms in input);
    let markup: TokenStream = sequence(&arms, || arm(context, &arms))?;
    Ok(quote! { { #markup } })
}
fn arm(context: &mut Context<'_>, input: ParseStream<'_>) -> Result<TokenStream> {
    let pat = Pat::parse_multi_with_leading_vert(input)?;
    let guard = if input.peek(Token![if]) {
        let kw = input.parse::<Token![if]>()?;
        let expr = input.parse::<Expr>()?;
        quote! { #kw #expr }
    } else {
        TokenStream::new()
    };
    let arrow = input.parse::<Token![=>]>()?;
    let statements = matches!(context, Context::BuilderAttribute(_) | Context::Stream(_));
    let body = node(context, input)?;
    let body = if statements {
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
    directive(&mut Context::BuilderAttribute(buf), input)
}
fn write_fmt(buf: &Ident, value: impl ToTokens) -> TokenStream {
    quote! {
        let _ = ::core::fmt::Write::write_fmt(&mut #buf, ::core::format_args!("{}", #value));
    }
}
fn attr_value(buf: &Ident, input: ParseStream<'_>) -> Result<TokenStream> {
    if input.peek(token::Paren) {
        return Ok(write_fmt(buf, attribute::expression(input)?));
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
    use rstest::{fixture, rstest};
    use syn::parse::Parser;

    use crate::schema;

    fn template(input: syn::parse::ParseStream<'_>) -> syn::Result<proc_macro2::TokenStream> {
        crate::parse::template(&schema::parse(input)?, input, &mut proc_macro2::TokenStream::new())
    }

    #[test]
    fn rejects_duplicate_forwarding_on_the_same_element() {
        let error =
            parse_with("kit; sofi; [{};]", "input attrs=(first) attrs=(second);").unwrap_err();
        assert!(error.to_string().contains("duplicate `attrs`"));
        let custom_err = parse_with(
            r#"kit; sofi; [{}; "ui-button" UiButton true [] [] {}]"#,
            "ui-button attrs=(first) attrs=(second);",
        )
        .unwrap_err();
        assert!(custom_err.to_string().contains("duplicate `attrs`"));
    }

    #[rstest::rstest]
    #[case("kit-button label=();")]
    #[case("button attrs=() {}")]
    #[case("ui-button attrs=() {}")]
    fn empty_attribute_expressions_are_diagnosed(#[case] markup: &str) {
        let schema = r#"kit; sofi; [{}; "ui-button" UiButton true [] [] {}]"#;
        let error = parse_with(schema, markup).unwrap_err();
        assert!(error.to_string().contains("expected an expression"));
    }

    #[test]
    fn two_and_three_group_schemas_can_share_a_template() {
        let schema = r#"kit; sofi; [{};
            "x-new" New false [] [] ["item-added"] {}
            "x-old" Old false [] [] {}
        ]"#;
        parse_with(schema, r#"x-new hx-trigger="item-added"; x-old;"#).unwrap();
    }

    #[cfg(feature = "htmx")]
    #[rstest::rstest]
    #[case(r###"input hx-target="##id";"###)]
    #[case(r#".panel hx-indicator="." {}"#)]
    #[case(r#"div hx-include="closest #" {}"#)]
    #[case(r#"div sse-connect=" " {}"#)]
    #[case(r#"x-new sse-swap="item added";"#)]
    #[case(r#"x-new sse-swap=("new,\ndone");"#)]
    #[case(r#"x-new hx-trigger="click, item-addde delay:1s";"#)]
    fn invalid_checked_literals_fail(#[case] markup: &str) {
        let schema = r#"kit; sofi; [{}; "x-new" New false [] [] ["item-added"] {}] @__sofi_htmx"#;
        parse_with(schema, markup).unwrap_err();
    }

    fn parse_with(schema: &str, markup: &str) -> syn::Result<proc_macro2::TokenStream> {
        let schema: proc_macro2::TokenStream = syn::parse_str(schema)?;
        let markup: proc_macro2::TokenStream = syn::parse_str(markup)?;
        template.parse2(quote! { #schema #markup })
    }

    #[fixture]
    fn card_schema_fixture() -> &'static str {
        r#"kit; sofi; [{ "title" title false };
            "x-card" Card true [] [] { "variant" variant false }
            "x-unused" Unused false [123] [] { 456 }
        ]"#
    }

    #[fixture]
    fn slot_schema_fixture() -> &'static str {
        r#"kit; sofi; [{ "slot" slot false };
            "x-card" Card true [] ["footer" "header"] {}
            "x-badge" Badge true [] [] {}
        ]"#
    }

    #[test]
    fn unescapes_raw_markup_names_only() {
        let schema = r#"kit; sofi; [{}; "ui-button" Button false [] [] { "type" r#type false }]"#;

        let raw =
            parse_with(schema, "r#label r#for=(r#type) { ui-r#button r#type=(r#type); }").unwrap();
        let plain = parse_with(schema, "label for=(r#type) { ui-button type=(r#type); }").unwrap();

        assert_eq!(raw.to_string(), plain.to_string());
    }

    #[rstest]
    #[case::empty("", "expected a CSS declaration `property: value;`")]
    #[case::non_ident_property("(name): 1;", "expected a CSS property name")]
    #[case::missing_colon(r#"color = "red";"#, "expected `:` after CSS property")]
    #[case::missing_value("opacity: ;", "expected a Rust expression for CSS value")]
    #[case::missing_semicolon(r#"opacity: 1 color: "red";"#, "expected `;` after CSS value")]
    fn rejects_malformed_style_declarations(#[case] body: &str, #[case] message: &str) {
        let markup = format!("div style={{ {body} }} {{}}");

        let error = parse_with("kit; sofi; [{};]", &markup).unwrap_err();

        assert!(error.to_string().ends_with(message), "{error}");
    }

    #[rstest]
    #[case::css_declaration(
        r#"color: "red";"#,
        r#"::maud::html! { div style = (::std::format!("color:{};", "red")) {} }"#
    )]
    #[case::markup_block(r#""color: red""#, r#"::maud::html! { div style = { "color: red" } {} }"#)]
    fn lowers_native_style_blocks(#[case] body: &str, #[case] expected: &str) {
        let markup = format!("div style={{ {body} }} {{}}");

        let actual = parse_with("kit; sofi; [{};]", &markup).unwrap();

        let expected: proc_macro2::TokenStream = syn::parse_str(expected).unwrap();
        assert_eq!(actual.to_string(), expected.to_string());
    }

    #[test]
    fn allows_open_names_and_declared_props() {
        let schema = r#"kit; sofi; [{}; "x-card" Card false [] [] { "clas" clas false "hx_get" getter false }]"#;
        let markup = r##"search popover { selectedcontent {} }
            svg viewBox="0 0 1 1" { use xlink:href="#icon"; }
            div.calss custom data-herf="a" aria-current="page" "clas"="x" x-bind:class=(classes) {}
            x-card clas="x" hx_get="x";
            kit-notice herf="x";"##;

        let lowered = parse_with(schema, markup).unwrap();

        assert!(lowered.to_string().contains(":: maud :: html !"));
    }

    #[cfg(feature = "htmx")]
    #[rstest]
    #[case::xh_dash(r#"a xh-get="/" {}"#, "did you mean `hx-get`?")]
    #[case::prop_block(r#"kit-card title={ a xh-get="/" {} };"#, "did you mean `hx-get`?")]
    #[case::snake_prop(r#"x-card hx_get="/";"#, "did you mean `hx-get`?")]
    #[case::no_dash(r#"a hxget="/" {}"#, "did you mean `hx-get`?")]
    #[case::missing_event(r#"div hx-on::="" {}"#, "expected an event name")]
    #[case::name_typo(
        r#"div HX-TARGT="" {}"#,
        "unknown htmx attribute `HX-TARGT`; did you mean `hx-target`?"
    )]
    fn rejects_invalid_htmx_attributes(#[case] markup: &str, #[case] expected: &str) {
        let schema = r#"kit; sofi; [{}; "x-card" Card false [] [] {}] @__sofi_htmx"#;

        let error = parse_with(schema, markup).unwrap_err();

        assert!(error.to_string().contains(expected), "{error}");
    }

    #[cfg(feature = "htmx")]
    #[test]
    fn allows_non_typo_htmx_attributes() {
        let markup = r#"a xh-custom="" "hx_get"="" HX-GET="/" hx-on="click: run()" hx-on--after-request="run()" {}
            kit-action hx_get="/" hx-on::after-request="run()";"#;

        let lowered = parse_with("kit; sofi; [{};] @__sofi_htmx", markup).unwrap();

        assert!(lowered.to_string().contains(":: maud :: html !"));
    }

    #[test]
    fn local_setters_override_global_exclusions() {
        let schema = r#"kit; sofi; [{ "hidden" global true "title" title false };
            "x-first" First false ["hidden"] [] { "hidden" local true }
            "x-next" Next false [] [] {}
        ]"#;

        let lowered = parse_with(schema, "x-first hidden; x-next hidden;").unwrap();

        let expected = quote! { ::maud::html! {
            ({ use kit::__SofiElement as _; kit::First::new().local(true) })
            ({ use kit::__SofiElement as _; kit::Next::new().global(true) })
        } };
        assert_eq!(lowered.to_string(), expected.to_string());
    }

    #[test]
    fn preserves_else_chains_before_next_directive() {
        let markup = quote! {
            div title=@if a { "A" } @else if b { "B" } @else { "C" };
            @if a { "D" } @else { "E" } @let f = 1;
        };

        let lowered = template.parse2(quote! { kit; sofi; [{};] #markup }).unwrap();

        assert_eq!(lowered.to_string(), quote! { ::maud::html! { #markup } }.to_string());
    }

    #[test]
    fn skips_unused_schemas_for_native_templates() {
        let schema = r#"kit; sofi; [{ invalid globals };
            "x-unused" Unused false [invalid excluded] [invalid slots] { invalid attrs }
        ]"#;

        let lowered = parse_with(schema, r#"div { span { "ok" } }"#).unwrap();

        let expected = quote! { ::maud::html! { div { span { "ok" } } } };
        assert_eq!(lowered.to_string(), expected.to_string());
    }

    #[rstest]
    fn lowers_repeated_nested_custom_elements(card_schema_fixture: &str) {
        let markup = r#"x-card variant="primary" {
            x-card title="inner" variant="secondary";
        }
        x-card variant="ghost";"#;

        parse_with(card_schema_fixture, markup).unwrap();
        let invalid = markup.replace("title=", "titl=");
        let error = parse_with(card_schema_fixture, &invalid).unwrap_err();
        assert_eq!(
            error.to_string(),
            "unknown attribute `titl` on `x-card`; did you mean `title`?"
        );
    }

    #[rstest]
    #[case::native_tag(
        "kit; sofi; [{};] @if ready { buton {} }",
        "unknown HTML tag `buton`; did you mean `button`?"
    )]
    #[case::native_attr(
        "kit; sofi; [{};] a herf=(url) {}",
        "unknown HTML attribute `herf`; did you mean `href`?"
    )]
    #[case::unicode_distance(
        r#"kit; sofi; [{}; "x-世界" First true [] [] {}] x-ab;"#,
        "unknown custom element `x-ab`; did you mean `x-世界`?"
    )]
    #[case::excluded_globals_tie_break(
        r#"kit; sofi; [{ "abc" first true "abb" second true }; "x-tag" Tag false ["abc"] [] { "abz" local true }] x-tag abc;"#,
        "unknown attribute `abc` on `x-tag`; did you mean `abb`?"
    )]
    #[case::unknown_tag_without_parsing_attrs(
        r#"kit; sofi; [{ invalid globals }; "x-card" Card true [invalid excluded] [invalid slots] { invalid attrs }] x-cart;"#,
        "unknown custom element `x-cart`; did you mean `x-card`?"
    )]
    #[case::unknown_attr_with_unparsed_siblings(
        r#"kit; sofi; [{ "title" title false "tabindex" tabindex false }; "x-card" Card true ["tabindex"] [] { "variant" variant false } "x-unused" Unused false [invalid] [invalid] { invalid }] x-card variants="primary";"#,
        "unknown attribute `variants` on `x-card`; did you mean `variant`?"
    )]
    fn suggests_closest_tag_and_attribute_names(#[case] input: &str, #[case] expected: &str) {
        let tokens: proc_macro2::TokenStream = syn::parse_str(input).unwrap();

        let error = template.parse2(tokens).unwrap_err();

        assert_eq!(error.to_string(), expected);
    }

    #[test]
    fn distinct_prefix_local_tag_is_not_flagged_as_cem_typo() {
        let tokens: proc_macro2::TokenStream =
            syn::parse_str(r#"kit; sofi; [{}; "ui-button" UiButton true [] [] {}] my-button;"#)
                .unwrap();
        let lowered = template.parse2(tokens).unwrap().to_string();
        assert!(lowered.contains("my_button ()"));
    }

    #[rstest]
    fn accepts_valid_static_and_dynamic_slots(slot_schema_fixture: &str) {
        let markup = r#"x-card {
            span slot="header" { "Title" }
            x-badge slot="footer";
            span slot=(dynamic_slot) {}
            span slot=[maybe_slot] {}
            div { span slot="nested-native-ok" {} }
            @if show { x-badge slot="header"; }
        }
        x-badge { span slot="no-cem-slots-ok" {} }"#;

        let lowered = parse_with(slot_schema_fixture, markup).unwrap();

        assert!(lowered.to_string().contains(":: maud :: html !"));
    }

    #[rstest]
    #[case::native_typo(
        r#"x-card { span slot="headr" {} }"#,
        "unknown slot `headr` on `x-card`; did you mean `header`? (valid slots: `footer`, `header`)"
    )]
    #[case::custom_unknown(
        r#"x-card { @match mode { _ => x-badge slot="unknown"; } }"#,
        "unknown slot `unknown` on `x-card` (valid slots: `footer`, `header`)"
    )]
    fn rejects_invalid_static_slots(
        slot_schema_fixture: &str,
        #[case] markup: &str,
        #[case] expected: &str,
    ) {
        let error = parse_with(slot_schema_fixture, markup).unwrap_err();

        assert_eq!(error.to_string(), expected);
    }

    fn expected_locals(builders: &[proc_macro2::TokenStream]) -> proc_macro2::TokenStream {
        quote! { #({
            @let mut __sofi_class = ::std::string::String::new();
            ({ use sofi::components::IntoRender as _; #builders.__sofi_into_render(&mut __sofi_class) })
        })* }
    }

    #[test]
    fn lowers_snake_case_local_tags_and_schema_tags_together() {
        let schema = r#"kit; sofi; [{}; "ui-button" Button true [] [] {}]"#;
        let markup =
            r#"app-action-button label="Go"; kit-badge; store-kit-card; acme-ui-row; ui-button;"#;

        let lowered = parse_with(schema, markup).unwrap();

        let locals = expected_locals(&[
            quote!(app_action_button().label("Go")),
            quote!(kit_badge()),
            quote!(store_kit_card()),
            quote!(acme_ui_row()),
        ]);
        let expected = quote! { ::maud::html! {
            #locals
            ({ use kit::__SofiElement as _; kit::Button::new() })
        } };
        assert_eq!(lowered.to_string(), expected.to_string());
    }

    #[test]
    fn lowers_enum_string_literals_and_rejects_unknown_variants() {
        let schema = r#"kit; sofi; [{};
            "sl-button" SlButton true [] [] {
                "variant" variant false [SlButtonVariant "primary" Primary "danger" Danger]
                "size" size false [SlButtonSize @ String "sm" Small]
            }
        ]"#;
        let lowered = parse_with(
            schema,
            r#"sl-button variant="danger" size="custom" { "Go" } sl-button variant=(dyn_var) size="sm";"#,
        )
        .unwrap();
        let text = lowered.to_string();
        assert!(text.contains(&quote!(kit::SlButtonVariant::Danger).to_string()), "{text}");
        assert!(
            text.contains(
                &quote!(kit::SlButtonSize::String(::std::string::String::from("custom")))
                    .to_string()
            ),
            "{text}"
        );
        assert!(text.contains(&quote!(.variant(dyn_var)).to_string()), "{text}");
        assert!(text.contains(&quote!(kit::SlButtonSize::Small).to_string()), "{text}");

        let err = parse_with(schema, r#"sl-button variant="primry";"#).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid value \"primry\" for attribute `variant`; did you mean `primary`?"
        );
    }
}
