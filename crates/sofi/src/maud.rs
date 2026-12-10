//! The maud backend of sofi: [`Maud`] adds `maud::Render` for each
//! generated element and `script_tags_markup`.
//!
//! A build script needs `sofi` with the `maud` feature as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi::maud::Errors> {
//!     sofi::maud::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a glob or a rename rule that does not parse fails where it
//! is parsed:
//!
//! ```no_run
//! use sofi::maud::{Elements, Codegen};
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let elements = Elements::new("node_modules/x-kit/custom-elements.json")
//!         .only(["x-*".parse()?])
//!         .except(["x-icon".parse()?])
//!         .rename(["x-*=acme-*".parse()?]);
//!     Ok(Codegen::file("elements.rs", elements).run()?)
//! }
//! ```
//!
//! Two libraries in one crate; nothing is written when either fails:
//!
//! ```no_run
//! use sofi::maud::{Elements, Errors, Codegen};
//!
//! fn main() -> Result<(), Errors> {
//!     Codegen::from([
//!         Codegen::file("shoelace.rs", Elements::new("vendor/shoelace.json")),
//!         Codegen::file("material.rs", Elements::new("vendor/material.json")),
//!     ])
//!     .run()
//! }
//! ```
//!
//! The generated code needs `maud = "0.27"` in `[dependencies]`. The crate
//! includes the file:
//!
//! ```ignore
//! include!(concat!(env!("OUT_DIR"), "/elements.rs"));
//! ```
//!
//! Each generated element struct has `new()` and one setter per attribute:
//!
//! ```
//! # use sofi_compile_tests::for_maud::button::{SlButton, SlButtonVariant};
//! let markup = maud::html! { form { (SlButton::new().variant(SlButtonVariant::Danger).children(maud::html! { "Delete" })) } };
//! assert_eq!(markup.into_string(), r#"<form><sl-button variant="danger">Delete</sl-button></form>"#);
//! ```

use std::path::PathBuf;

use crate::backend::{self, Content, Equality};
pub use crate::{Codegen, Errors};
use quote::quote;

/// The elements of a manifest, generated with [`Maud`].
pub type Elements = crate::Elements<Maud>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Maud`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Elements::build(manifest)
}

/// `maud::Render` for each element, and `script_tags_markup`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Maud;

impl backend::Generator for Maud {
    const NAME: &'static str = "maud";
    const NOTE: &'static str = " Needs the `maud` crate.";

    fn content(&self) -> Content {
        // `maud::Markup` is already escaped.
        Content::Foreign {
            ty: quote! { maud::Markup },
            param: quote! { impl maud::Render },
            write: quote! { f.write_str(&value.0)?; },
            convert: |arg| quote! { maud::Render::render(&#arg) },
            equality: Equality::NotComparable,
        }
    }

    fn element_items(&self, element: &backend::ElementCode<'_>) -> backend::BackendOutput {
        let name = element.struct_name;
        // The element's `Display` output is already HTML: write it unescaped.
        backend::BackendOutput {
            tokens: quote! {
                impl maud::Render for #name {
                    fn render_to(&self, buf: &mut String) {
                        let _ = self.write_html(buf);
                    }
                }
            },
            ..backend::BackendOutput::default()
        }
    }

    fn module_items(&self, module: &backend::ModuleCode<'_>) -> backend::BackendOutput {
        let scripts = module.tag.map(script_markup);
        let bundle = module.bundle_url.map(bundle_head);
        backend::BackendOutput {
            tokens: quote! { #scripts #bundle },
            ..backend::BackendOutput::default()
        }
    }
}

fn bundle_head(url: &str) -> proc_macro2::TokenStream {
    quote! {
        /// Loads the self-contained module produced by `sofi sync --bundle`.
        /// Call once in the document head, not in individual fragments.
        ///
        /// # Examples
        ///
        /// In a Maud layout: `maud::html! { head { (ui::bundle_head_markup()) } }`
        /// (where `ui` is this generated module).
        #[must_use]
        pub fn bundle_head_markup() -> maud::Markup {
            maud::html! { script type="module" src=(#url) {} }
        }
    }
}

/// Maud markup for a page that registers tags through import maps.
fn script_markup(tag: &proc_macro2::Ident) -> proc_macro2::TokenStream {
    quote! {
        /// [`script_tags`] as maud markup.
        #[must_use]
        pub fn script_tags_markup(tags: &[#tag]) -> maud::Markup {
            maud::PreEscaped(script_tags(tags))
        }

        /// [`import_map`] as maud markup.
        #[must_use]
        pub fn import_map_markup() -> maud::Markup {
            maud::PreEscaped(import_map())
        }

        /// [`preload_tags`] as maud markup.
        #[must_use]
        pub fn preload_tags_markup(tags: &[#tag]) -> maud::Markup {
            maud::PreEscaped(preload_tags(tags))
        }

        /// [`head_tags`] as maud markup.
        #[must_use]
        pub fn head_markup(tags: &[#tag]) -> maud::Markup {
            maud::PreEscaped(head_tags(tags))
        }

        /// [`render_page`] with its head tags wrapped as maud markup.
        #[must_use]
        pub fn render_page_markup<R>(render: impl FnOnce() -> R) -> (R, maud::Markup) {
            let (out, head) = render_page(render);
            (out, maud::PreEscaped(head))
        }
    }
}
