//! Emits in-memory Rust bindings, browser script helpers, and embedded asset tables for custom elements.
//!
//! Enable `engine` for [`ir`] and [`engine::PreparedModule::emit`], or `assets` for [`asset_helpers`].
//!
//! ```
//! # use quote::{format_ident, quote};
//! use sofi_codegen::{Script, escaping, import_map, registration};
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let tag = "x-panel".parse()?;
//! # let variant = format_ident!("XPanel");
//! # let panel = Script { tag: &tag, variant: &variant, builder: None, module: "kit/panel.js", dependencies: &[], preload: None };
//! let map = import_map(r#"{"imports":{"kit/":"/kit/"}}"#);
//! let scripts = registration(&format_ident!("Tag"), &[panel]);
//! let writer = escaping();
//! # syn::parse2::<syn::File>(quote! { #map #scripts #writer })?;
//! # Ok(())
//! # }
//! ```
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

#[cfg(feature = "assets")]
mod assets;
#[cfg(feature = "engine")]
mod backend;
#[cfg(feature = "dioxus")]
mod dioxus;
#[cfg(feature = "engine")]
pub mod engine;
mod guard;
#[cfg(feature = "engine")]
pub mod ir;
#[cfg(feature = "leptos")]
mod leptos;
#[cfg(feature = "maud")]
mod maud;
mod scripts;

#[cfg(feature = "assets")]
pub use assets::{Head, HeadMarkup, OutputMode, asset_helpers, is_compressible_asset};
#[cfg(feature = "engine")]
pub use backend::{Backend, Html};
#[cfg(feature = "dioxus")]
pub use dioxus::Dioxus;
pub use guard::bundle_head;
#[cfg(feature = "leptos")]
pub use leptos::Leptos;
#[cfg(feature = "maud")]
pub use maud::{Maud, TypedMaud};
use proc_macro2::TokenStream;
use quote::quote;
pub use scripts::{Script, import_map, registration, stylesheets};

/// Emits the escaping writer shared by preload URLs, attributes and text.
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
        fn write_escaped<W: core::fmt::Write + ?core::marker::Sized>(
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
