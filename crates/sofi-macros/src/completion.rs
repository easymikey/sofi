//! Source-mapped Rust paths for Maud names. Keep the original identifier at the end
//! of each path, including in speculative expansions with an incomplete name.
use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{ToTokens, quote};
use syn::Ident;

use crate::{
    attribute::Name,
    local,
    parse::Markup,
    schema::{Element, Kit},
};

fn ident(tokens: TokenStream) -> Option<Ident> {
    let mut parts = tokens.into_iter();
    let TokenTree::Ident(part) = parts.next()? else { return None };
    if parts.next().is_some() {
        return None;
    }
    segment(&part)
}

// Rust keywords such as `type` are legal Maud names. Even cfg-disabled paths
// must parse, so use the raw spelling where possible and skip path roots.
fn segment(part: &Ident) -> Option<Ident> {
    local::ident(&part.to_string(), part.span()).ok()
}

fn hint(markup: &mut Markup<'_>, path: &TokenStream) {
    quote! { let _ = #path; }.to_tokens(markup.hints);
}

pub(crate) fn local_tag(markup: &mut Markup<'_>, name: &Name) {
    let Ok(func) = local::rust_name(name) else { return };
    for part in name.tokens.clone().into_iter().filter_map(|token| match token {
        TokenTree::Ident(part) => Some(part),
        TokenTree::Group(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => None,
    }) {
        let mut mapped = func.clone();
        mapped.set_span(part.span());
        hint(markup, &quote!(#mapped));
    }
}

pub(crate) fn local_builder(markup: &mut Markup<'_>, constructor: &TokenStream) {
    hint(markup, constructor);
}

pub(crate) fn local_prop(markup: &mut Markup<'_>, constructor: &TokenStream, method: &Ident) {
    hint(markup, &quote!(#constructor.#method()));
}

fn catalog(kit: &Kit<'_>) -> TokenStream {
    let runtime = &kit.runtime;
    quote!(#runtime::completions)
}

pub(crate) fn complete_custom_tag(markup: &mut Markup<'_>, name: &Name) {
    let path = &markup.kit.path;
    kebab(markup, &quote!(#path::__sofi_completions::tags), name);
}

pub(crate) fn complete_native_tag(markup: &mut Markup<'_>, name: &Name) -> Option<Ident> {
    let mut tag = ident(name.tokens.clone())?;
    let catalog = catalog(markup.kit);
    hint(markup, &quote!(#catalog::tags::#tag));
    // As an attribute namespace this is no longer the user's completion target.
    tag.set_span(Span::call_site());
    Some(tag)
}

pub(crate) fn complete_native_attr(markup: &mut Markup<'_>, tag: Option<&Ident>, name: &Name) {
    let Some(attr) = ident(name.tokens.clone()) else {
        return prefixed_attr(markup, name);
    };
    let catalog = catalog(markup.kit);
    let scope = if let Some(tag) = tag { quote!(attrs::#tag) } else { quote!(global) };
    hint(markup, &quote!(#catalog::#scope::#attr));
}

fn prefixed_attr(markup: &mut Markup<'_>, name: &Name) {
    let scope = match name.text.split_once('-') {
        Some(("aria", _)) => quote!(aria),
        Some(("hx", _)) => quote!(hx),
        _ => return,
    };
    let mut suffix = name.tokens.clone().into_iter().skip(2);
    let attr = match suffix.next() {
        Some(TokenTree::Ident(part)) if suffix.next().is_none() => segment(&part),
        None => Some(Ident::new("placeholder", Span::call_site())),
        _ => None,
    };
    if let Some(attr) = attr {
        let catalog = catalog(markup.kit);
        hint(markup, &quote!(#catalog::#scope::#attr));
    }
}

pub(crate) fn complete_custom_attr(
    markup: &mut Markup<'_>,
    tag: &str,
    schema: &Element<'_>,
    name: &Name,
) {
    // A component's declared group wins over the generic raw-attribute catalog.
    if let Some((prefix @ ("aria" | "hx"), _)) = name.text.split_once('-')
        && !schema.names().any(|key| key.split_once('-').is_some_and(|(group, _)| group == prefix))
    {
        return prefixed_attr(markup, name);
    }
    let path = &markup.kit.path;
    let Ok(scope) = syn::parse_str::<Ident>(&format!("t_{}", tag.replace('-', "_"))) else {
        return;
    };
    kebab(markup, &quote!(#path::__sofi_completions::attrs::#scope), name);
}

// `ui-icon-button` yields `root::ui`, `p_ui::icon`, `p_ui_icon::button`.
// A trailing dash needs a counterpart to the next speculative identifier.
fn kebab(markup: &mut Markup<'_>, base: &TokenStream, name: &Name) {
    if name.text.contains(':') {
        return;
    }
    let parts = name.tokens.clone().into_iter().step_by(2);
    let tail = name
        .text
        .ends_with('-')
        .then(|| TokenTree::Ident(Ident::new("placeholder", Span::call_site())));
    let mut prefix = String::from("p");
    let mut tokens = parts.chain(tail);
    while let Some(next) = tokens.next().and_then(|token| kebab_part(markup, base, &prefix, token))
    {
        prefix = next;
    }
}

fn kebab_part(
    markup: &mut Markup<'_>,
    base: &TokenStream,
    prefix: &str,
    token: TokenTree,
) -> Option<String> {
    let TokenTree::Ident(part) = token else { return None };
    let scope = if prefix == "p" { "root" } else { prefix };
    let scope = syn::parse_str::<Ident>(scope).ok()?;
    let next = format!("{prefix}_{part}");
    let ident = segment(&part)?;
    hint(markup, &quote!(#base::#scope::#ident));
    Some(next)
}

#[cfg(test)]
mod tests {
    use proc_macro2::{TokenStream, TokenTree};
    use quote::quote;

    use crate::parse::expand;

    fn sources(tokens: TokenStream, name: &str) -> Vec<String> {
        let source = |token| match token {
            TokenTree::Group(group) => sources(group.stream(), name),
            TokenTree::Ident(ident) if ident == name => vec![ident.span().source_text().unwrap()],
            TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => Vec::new(),
        };
        tokens.into_iter().flat_map(source).collect()
    }

    #[test]
    fn incomplete_member_access_keeps_spanned_local_calls_and_hints() {
        let input = "kit; renamed; [{};]
            app-search-bar label=(user.); input attrs=(user.);";
        let tokens = expand(input.parse().unwrap());
        let code = tokens.to_string();
        assert!(code.contains(&quote!(app_search_bar().label(user.)).to_string()), "{code}");
        assert!(!code.contains("compile_error"));
        let builders = sources(tokens.clone(), "app_search_bar");
        assert_eq!(
            builders,
            ["app", "search", "bar", "app-search-bar", "app-search-bar", "app-search-bar"]
        );
        assert_eq!(sources(tokens, "label"), ["label", "label"]);
    }

    #[test]
    fn keyword_props_keep_source_spans_on_hints_and_suffixed_setters() {
        let input = r#"kit; renamed; [{};]
            my-button type="submit" r#for=[label] async?[ready];"#;
        let tokens = expand(input.parse().unwrap());

        assert_eq!(sources(tokens.clone(), "r#type"), ["type", "type"]);
        assert_eq!(sources(tokens.clone(), "for_opt"), ["r#for"]);
        assert_eq!(sources(tokens, "async_if"), ["async"]);
    }

    #[test]
    fn unfinished_local_setter_keeps_the_builder_path() {
        let tokens = expand(quote! {
            kit; renamed; [{};]
            app-search-bar lab=
        });
        let hint = quote!(app_search_bar().lab());
        assert!(tokens.to_string().contains(&hint.to_string()));
    }

    #[test]
    fn unfinished_tag_keeps_the_setter_argument_for_completion() {
        let tokens = expand(quote! {
            kit; renamed; [{};]
            app-button label=(user.)
        });
        let hint = quote!(app_button().label(user.));
        assert!(tokens.to_string().contains(&hint.to_string()));
    }

    #[test]
    fn preserves_incomplete_attribute_completion_paths() {
        let tokens = expand(quote! {
            crate::ui; renamed; [{}; "ui-icon-button" Button false [] [] { "label" label false }]
            @if ready { div class="wrapper" { ui-icon-button la= } }
        });

        let expanded = tokens.to_string();
        let paths = [
            quote!(renamed::completions::attrs::div::class),
            quote!(crate::ui::__sofi_completions::tags::p_ui_icon::button),
            quote!(crate::ui::__sofi_completions::attrs::t_ui_icon_button::root::la),
        ];

        assert!(paths.iter().all(|path| expanded.contains(&path.to_string())), "{expanded}");
        assert!(expanded.contains("unknown attribute `la` on `ui-icon-button`"));
    }

    #[test]
    fn emits_valid_rust_for_keyword_hints() {
        let tokens = expand(quote! {
            kit; renamed; [{};]
            svg { use xlink:href="#id"; }
            input type="text" gen="value" aria-label="Search";
            div self crate super data-label="value" {}
        });

        let expanded = tokens.to_string();

        assert!(expanded.contains(&quote!(renamed::completions::aria::label).to_string()));
        assert!(!expanded.contains("compile_error"));
        syn::parse2::<syn::ExprBlock>(tokens).unwrap();
    }
}
