//! Implementation detail of `sofi::maud_html!`.
mod attribute;
#[cfg(feature = "experimental-components")]
mod component;
#[cfg(feature = "experimental-htmx")]
mod htmx;
#[cfg(feature = "experimental-components")]
mod local;
mod lower;
mod parse;
mod schema;

use syn::parse::Parser;

/// Lowers markup using the name table supplied by generated bindings.
#[proc_macro]
pub fn lower_maud(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    parse::template.parse2(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

#[cfg(feature = "experimental-components")]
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

#[cfg(feature = "experimental-components")]
/// Derives a compile-time checked prop builder for a `#[component(props)]` struct; see `sofi::Props`.
#[proc_macro_derive(Props, attributes(prop))]
pub fn derive_props(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    component::expand_props_derive(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Checks the literal passed to `sofi::hx_swap!` before constructing the typed value.
#[cfg(feature = "experimental-htmx")]
#[proc_macro]
pub fn checked_swap(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    syn::parse2::<htmx::SwapLiteral>(input.into())
        .map(quote::ToTokens::into_token_stream)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
