//! Generates Rust bindings for custom element scripts and embedded assets.
//!
//! The `sofi` build-script library resolves imports, chooses Rust names and
//! writes the files. This crate consumes those decisions and returns tokens;
//! it never reads a manifest, invokes a formatter or opens an asset.
//!
//! Generate one import map and one set of registration helpers per module.
//! Include [`escaping`] once, even when element renderers also use it.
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
//! let writers = escaping();
//! let module = quote! { #map #scripts #writers };
//! # syn::parse2::<syn::File>(module)?;
//! # Ok(())
//! # }
//! ```
//!
//! The `assets` feature also emits the bundle's static file table and an
//! optional Axum router. No web framework is linked into this generator.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

#[cfg(feature = "assets")]
mod assets;
mod guard;
mod scripts;

use proc_macro2::TokenStream;
use quote::quote;

#[cfg(feature = "assets")]
pub use assets::{Head, HeadMarkup, OutputMode, asset_helpers};
pub use guard::bundle_head;
pub use scripts::{Script, import_map, registration};

/// Emits the escaping writers shared by preload URLs, attributes and text.
///
/// # Examples
///
/// ```
/// let writers = sofi_codegen::escaping();
/// # syn::parse2::<syn::File>(writers)?;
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

        fn write_escaped_display(
            f: &mut core::fmt::Formatter<'_>,
            value: &dyn core::fmt::Display,
        ) -> core::fmt::Result {
            struct EscapeWriter<'a, 'b>(&'a mut core::fmt::Formatter<'b>);
            impl core::fmt::Write for EscapeWriter<'_, '_> {
                fn write_str(&mut self, s: &str) -> core::fmt::Result {
                    write_escaped(self.0, s)
                }
            }
            core::fmt::Write::write_fmt(&mut EscapeWriter(f), format_args!("{value}"))
        }
    }
}
