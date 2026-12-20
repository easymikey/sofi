//! Generates Rust bindings for custom elements, their scripts and embedded assets.
//!
//! The `sofi` build-script library reads manifests, resolves types and imports,
//! and writes files. This crate emits Rust in memory, without opening assets
//! or invoking external tools. The optional `engine` feature adds the prepared
//! element model in `sofi_codegen::ir` and the sealed backends used by
//! `sofi_codegen::engine::PreparedModule::emit`. Script helpers work on their own.
//!
//! Generate one import map and one set of registration helpers per module.
//! For nonempty registration, include [`escaping`] once. Element renderers
//! can reuse the same writer.
//!
//! ```
//! use quote::{format_ident, quote};
//! use sofi_codegen::{Script, escaping, import_map, registration};
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let panel = Script {
//!     tag: &"x-panel".parse()?, variant: &format_ident!("XPanel"),
//!     builder: None, module: "kit/panel.js", dependencies: &[],
//!     preload: Some("/kit/panel.js"),
//! };
//! let map = import_map(r#"{"imports":{"kit/":"/kit/"}}"#);
//! let scripts = registration(&format_ident!("Tag"), &[panel]);
//! let writer = escaping();
//! let module = quote! { #map #scripts #writer };
//! # syn::parse2::<syn::File>(module)?;
//! # Ok(())
//! # }
//! ```
//!
//! The `assets` feature also emits the bundle's static file table and an
//! optional Axum router. No web framework is linked into this generator.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

#[cfg(feature = "askama")]
mod askama;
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

use proc_macro2::TokenStream;
use quote::quote;
#[cfg(feature = "engine")]
use sofi_types::codegen::{Diagnostic, Error, Unsupported};

#[cfg(feature = "askama")]
pub use askama::Askama;
#[cfg(feature = "assets")]
pub use assets::{Head, HeadMarkup, OutputMode, asset_helpers};
#[cfg(feature = "engine")]
pub use backend::{Backend, Html};
#[cfg(feature = "dioxus")]
pub use dioxus::Dioxus;
pub use guard::bundle_head;
#[cfg(feature = "leptos")]
pub use leptos::Leptos;
#[cfg(feature = "maud")]
pub use maud::{Maud, TypedMaud};
pub use scripts::{Script, import_map, registration};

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
