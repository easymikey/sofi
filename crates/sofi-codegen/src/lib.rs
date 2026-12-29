//! Emits Rust bindings and embedded assets for custom elements in memory.
//!
//! Enable `engine` for Maud builders and typed templates, or `assets` for embedded asset tables.
//!
//! ```
//! # #[cfg(feature = "engine")] {
//! use sofi_codegen::engine::PreparedModule;
//! let kit = PreparedModule::new("kit.json", &[]);
//! let bindings = kit.emit();
//! assert!(bindings.diagnostics.is_empty());
//! # }
//! ```
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

#[cfg(feature = "assets")]
mod assets;
#[cfg(feature = "engine")]
pub mod engine;
mod guard;
#[cfg(feature = "engine")]
pub mod ir;
#[cfg(feature = "engine")]
mod maud;

#[cfg(feature = "assets")]
pub use assets::{Head, OutputMode, asset_helpers, is_compressible_asset};
pub use guard::bundle_head;
use proc_macro2::TokenStream;
use quote::quote;
pub use sofi_types::MaudVersion;

#[cfg(any(feature = "engine", feature = "assets"))]
fn static_markup(version: MaudVersion) -> (TokenStream, TokenStream) {
    match version {
        MaudVersion::V027 => (quote!(::maud::PreEscaped<&'static str>), quote!(::maud::PreEscaped)),
        MaudVersion::V028 => {
            (quote!(::maud::Html), quote!(::maud::Html::from_already_escaped_const))
        }
    }
}

/// Emits stylesheet URL constants and escaped links in declaration order.
///
/// # Examples
///
/// ```
/// let items = sofi_codegen::stylesheets(&["/vendor/kit@1.0.0/theme.css"]);
/// # syn::parse2::<syn::File>(items)?;
/// # Ok::<(), syn::Error>(())
/// ```
#[must_use]
pub fn stylesheets(urls: &[&str]) -> TokenStream {
    let links = guard::stylesheet_links(&mut urls.iter().copied());
    quote! {
        #[doc = " Public URLs of configured stylesheets, in package declaration order."]
        pub const STYLESHEET_URLS: &[&str] = &[#(#urls),*];
        #[doc = " Stylesheet links for [`STYLESHEET_URLS`]."]
        pub const STYLESHEET_TAGS: &str = #links;
    }
}

/// Emits the escaping writer shared by attributes and text.
///
/// # Examples
///
/// ```
/// let writer = sofi_codegen::escaping();
/// # syn::parse2::<syn::File>(writer)?;
/// # Ok::<(), syn::Error>(())
/// ```
#[must_use]
pub fn escaping() -> TokenStream {
    quote! {
        fn write_escaped<W: core::fmt::Write + ?Sized>(
            f: &mut W,
            value: &str,
        ) -> core::fmt::Result {
            let mut last = 0;
            for (idx, byte) in value.bytes().enumerate() {
                let escaped = match byte {
                    b'&' => "&amp;",
                    b'"' => "&quot;",
                    b'<' => "&lt;",
                    b'>' => "&gt;",
                    b'\'' => "&#39;",
                    _ => continue,
                };
                f.write_str(value.get(last..idx).unwrap_or_default())?;
                f.write_str(escaped)?;
                last = idx + 1;
            }
            f.write_str(value.get(last..).unwrap_or_default())
        }
    }
}
