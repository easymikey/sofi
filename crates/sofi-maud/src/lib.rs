//! The maud port of sofi: [`Maud`] adds `maud::Render` for each
//! generated element and `script_markup`.
//!
//! A build script needs only `sofi-maud` as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi_maud::Errors> {
//!     sofi_maud::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a bad glob, a bad rename pattern and a missing manifest
//! arrive together:
//!
//! ```no_run
//! use sofi_maud::{Elements, Errors, Plan};
//!
//! fn main() -> Result<(), Errors> {
//!     let elements = Elements::new("node_modules/x-kit/custom-elements.json")
//!         .only(["x-*"])
//!         .except(["x-icon"])
//!         .rename("x-*", "acme-*");
//!     Plan::file("elements.rs", elements).run()
//! }
//! ```
//!
//! Two libraries in one crate; nothing is written when either fails:
//!
//! ```no_run
//! use sofi_maud::{Elements, Errors, Plan};
//!
//! fn main() -> Result<(), Errors> {
//!     Plan::from([
//!         Plan::file("shoelace.rs", Elements::new("vendor/shoelace.json")),
//!         Plan::file("material.rs", Elements::new("vendor/material.json")),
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
//! # mod elements { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/button.rs")); }
//! # use elements::{SlButton, SlButtonVariant};
//! let markup = maud::html! { form { (SlButton::new().variant(SlButtonVariant::Danger).children(maud::html! { "Delete" })) } };
//! assert_eq!(markup.into_string(), r#"<form><sl-button variant="danger">Delete</sl-button></form>"#);
//! ```
//!
//! A set attribute has a value of its type; an absent one is not set:
//!
//! ```compile_fail
//! # mod elements { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/button.rs")); }
//! # use elements::SlButton;
//! let _ = SlButton::new().label(None::<String>);
//! ```
//!
//! Generated enums are not built from text:
//!
//! ```compile_fail
//! # mod elements { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/button.rs")); }
//! # use elements::SlButton;
//! let _ = SlButton::new().variant("primary");
//! ```
//!
//! A boolean attribute states its value:
//!
//! ```compile_fail
//! # mod elements { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/button.rs")); }
//! # use elements::SlButton;
//! let _ = SlButton::new().disabled();
//! ```
//!
//! A built element is used:
//!
//! ```compile_fail
//! #![deny(unused_must_use)]
//! # mod elements { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/button.rs")); }
//! # use elements::SlButton;
//! SlButton::new().disabled(true);
//! ```

use std::path::PathBuf;

use quote::quote;
use sofi_core::{Backend, Content, Equality, backend};
pub use sofi_core::{Errors, Plan};

/// The elements of a manifest, generated with [`Maud`].
pub type Elements = sofi_core::Elements<Maud>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Maud`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Plan::file("elements.rs", Elements::new(manifest)).run()
}

/// `maud::Render` for each element, and `script_markup`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Maud;

impl Backend for Maud {
    const NAME: &'static str = "maud";
    const NOTE: &'static str = " Needs the `maud` crate.";

    fn content(&self) -> Content {
        // `maud::Markup` is already escaped.
        Content::Foreign {
            ty: quote! { maud::Markup },
            write: quote! { f.write_str(&value.0)?; },
            equality: Equality::NotComparable,
        }
    }

    fn element_items(
        &self,
        element: &backend::ElementCode<'_>,
    ) -> backend::BackendOutput {
        let allow = backend::expect_deprecated(element.element.deprecated.as_ref());
        let name = element.struct_name;
        // The element's `Display` output is already HTML: write it unescaped.
        backend::BackendOutput {
            tokens: quote! {
                #allow
                impl maud::Render for #name {
                    fn render_to(&self, buf: &mut String) {
                        buf.push_str(&self.to_string());
                    }
                }
            },
            ..backend::BackendOutput::default()
        }
    }

    fn module_items(
        &self,
        _module: &backend::ModuleCode<'_>,
    ) -> backend::BackendOutput {
        backend::BackendOutput {
            tokens: quote! {
                /// [`script_tags`] as maud markup.
                #[must_use]
                pub fn script_markup(tags: &[Tag]) -> maud::Markup {
                    maud::PreEscaped(script_tags(tags))
                }

                /// [`importmap`] as maud markup.
                #[must_use]
                pub fn importmap_markup() -> maud::Markup {
                    maud::PreEscaped(importmap())
                }
            },
            ..backend::BackendOutput::default()
        }
    }
}
