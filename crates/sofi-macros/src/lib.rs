//! Implementation detail of `sofi::maud_html!`.
mod local;
mod lower;
mod parse;

use syn::parse::Parser;

/// Lowers markup using the name table supplied by generated bindings.
#[proc_macro]
pub fn lower_maud(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    parse::template.parse2(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}
