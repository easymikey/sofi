//! Implementation detail of `sofi::maud_html!`.
mod attribute;
mod completion;
mod component;
#[cfg(feature = "htmx")]
mod htmx;
mod local;
mod lower;
mod parse;
mod schema;

/// Lowers markup using the name table supplied by generated bindings.
#[proc_macro]
pub fn lower_maud(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    parse::expand(input.into()).into()
}

/// Turns a function into a local `maud::Render` component; see `sofi::component`.
#[proc_macro_attribute]
pub fn component(
    args: proc_macro::TokenStream,
    input: proc_macro::TokenStream,
) -> proc_macro::TokenStream {
    component::expand(&args.into(), input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives a compile-time checked prop builder for a component; see `sofi::Props`.
#[proc_macro_derive(Props, attributes(prop, props))]
pub fn derive_props(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    component::expand_props_derive(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Checks the literal passed to `sofi::hx_swap!` before constructing the typed value.
#[cfg(feature = "htmx")]
#[proc_macro]
pub fn checked_swap(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    syn::parse2::<htmx::SwapLiteral>(input.into())
        .map(quote::ToTokens::into_token_stream)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emits a `#[macro_export]` `html!` wrapper whose `$crate` resolves to the defining UI crate.
#[doc(hidden)]
#[proc_macro]
pub fn export_ui_html(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    expand_export_ui_html(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

fn expand_export_ui_html(input: proc_macro2::TokenStream) -> syn::Result<proc_macro2::TokenStream> {
    use proc_macro2::{Punct, Spacing, TokenTree};
    use quote::quote;
    use syn::{Ident, Token, bracketed, ext::IdentExt, parse::Parser, punctuated::Punctuated};

    let parser = |stream: syn::parse::ParseStream<'_>| {
        let sofi: TokenTree = stream.parse()?;
        stream.parse::<Token![;]>()?;
        let root = stream.call(Ident::parse_any)?;
        stream.parse::<Token![;]>()?;
        let tail_inner;
        bracketed!(tail_inner in stream);
        let tail = Punctuated::<Ident, Token![::]>::parse_terminated(&tail_inner)?;
        stream.parse::<Token![;]>()?;
        let mode_inner;
        bracketed!(mode_inner in stream);
        let mode: Option<Ident> = mode_inner.parse()?;
        Ok((sofi, root, tail, mode))
    };
    let (sofi, root, tail, mode) = parser.parse2(input)?;
    let call_site = root.span();
    let mut dollar = Punct::new('$', Spacing::Alone);
    dollar.set_span(call_site);
    let crate_ident = Ident::new("crate", call_site);
    let export_ident = Ident::new("__sofi_exported_ui_html", call_site);
    let html_ident = Ident::new("html", call_site);
    let tail_segments = tail.iter();
    let mode_prefix = mode.map(|m| quote! { #m; });
    Ok(quote! {
        #[doc(hidden)]
        #[macro_export]
        macro_rules! #export_ident {
            (#dollar(#dollar markup:tt)*) => {
                #sofi::maud_html!(#mode_prefix #dollar #crate_ident #(:: #tail_segments)*; #dollar(#dollar markup)*)
            };
        }
        #[doc(inline)]
        pub use #export_ident as #html_ident;
    })
}
