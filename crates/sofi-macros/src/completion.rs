//! Source-mapped Rust paths for Maud names. Keep the original identifier at the end
//! of each path, including in speculative expansions with an incomplete name.
use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{ToTokens, quote};
use syn::Ident;

use crate::{
    attribute::Name,
    parse::Markup,
    schema::{Element, Kit},
};

fn ident(tokens: TokenStream) -> Option<Ident> {
    let mut parts = tokens.into_iter();
    let TokenTree::Ident(part) = parts.next()? else { return None };
    if parts.next().is_some() {
        return None;
    }
    segment(part)
}

// Rust keywords such as `type` are legal Maud names. Even cfg-disabled paths
// must parse, so use the raw spelling where possible and skip path roots.
fn segment(part: Ident) -> Option<Ident> {
    if part != "gen" && syn::parse2::<Ident>(part.to_token_stream()).is_ok() {
        return Some(part);
    }
    let mut raw = syn::parse_str::<Ident>(&format!("r#{part}")).ok()?;
    raw.set_span(part.span());
    Some(raw)
}

fn hint(markup: &mut Markup<'_>, path: &TokenStream) {
    quote! { let _ = #path; }.to_tokens(markup.hints);
}

fn catalog(kit: &Kit) -> TokenStream {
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
        Some(TokenTree::Ident(part)) if suffix.next().is_none() => segment(part),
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
    let ident = segment(part)?;
    hint(markup, &quote!(#base::#scope::#ident));
    Some(next)
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use crate::parse::expand;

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
