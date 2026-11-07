//! The maud port of sofi: [`MaudBackend`] adds `maud::Render` for each
//! generated element and `script_markup`.
//!
//! A build script needs only `sofi-maud` as a build-dependency:
//!
//! ```no_run
//! // build.rs
//! fn main() -> Result<(), sofi_maud::Error> {
//!     sofi_maud::builder("node_modules/x-kit/custom-elements.json")
//!         .tags(["x-*"])
//!         .run()?;
//!     Ok(())
//! }
//! ```
//!
//! The generated code needs `maud = "0.27"` in `[dependencies]`. The crate
//! includes the file:
//!
//! ```ignore
//! include!(concat!(env!("OUT_DIR"), "/elements.rs"));
//! ```

use std::path::PathBuf;

use quote::quote;
pub use sofi_core::{self, Builder, Error};
use sofi_core::{Backend, Content, Equality, Interop, LayoutSupport, Scripts, port};

/// A [`Builder`] for the `custom-elements.json` at `manifest`,
/// with [`MaudBackend`].
pub fn builder(manifest: impl Into<PathBuf>) -> Builder {
    Builder::new(manifest).backend(MaudBackend)
}

/// `maud::Render` for each element, and `script_markup`.
#[derive(Debug, Clone, Copy, Default)]
pub struct MaudBackend;

impl Backend for MaudBackend {
    fn name(&self) -> &'static str {
        "maud"
    }

    fn header_note(&self) -> &'static str {
        " Needs the `maud` crate."
    }

    fn content(&self) -> Content {
        // `maud::Markup` is already escaped.
        Content::Foreign {
            ty: quote! { maud::Markup },
            write: quote! { f.write_str(&value.0)?; },
            equality: Equality::NotComparable,
        }
    }

    fn interop(&self) -> Interop {
        Interop::ServerOnly
    }

    fn scripts(&self) -> Scripts {
        Scripts::Included
    }

    fn layouts(&self) -> LayoutSupport {
        LayoutSupport::AnyLayout
    }

    fn element_items(&self, element: &port::ElementCode<'_>) -> port::Emitted {
        let allow = port::expect_deprecated(element.element.deprecated.as_ref());
        let name = element.struct_name;
        // The element's `Display` output is already HTML: write it unescaped.
        port::Emitted {
            tokens: quote! {
                #allow
                impl maud::Render for #name {
                    fn render_to(&self, buf: &mut String) {
                        buf.push_str(&self.to_string());
                    }
                }
            },
            ..port::Emitted::default()
        }
    }

    fn module_items(&self, _module: &port::ModuleCode<'_>) -> port::Emitted {
        port::Emitted {
            tokens: quote! {
                /// [`script_tags`] as maud markup.
                #[must_use]
                pub fn script_markup(tags: &[&str], base: &str) -> maud::Markup {
                    maud::PreEscaped(script_tags(tags, base))
                }
            },
            ..port::Emitted::default()
        }
    }
}
