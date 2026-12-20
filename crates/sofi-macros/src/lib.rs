//! Implementation detail of `sofi::maud_html!`.
#[cfg(feature = "experimental-components")]
mod component;
#[cfg(feature = "experimental-htmx")]
mod htmx;
#[cfg(feature = "experimental-components")]
mod local;
mod lower;
mod parse;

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
