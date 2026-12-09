//! The Askama backend of sofi: [`Askama`] adds `askama::filters::HtmlSafe`
//! and `askama::FastWritable` for each generated element, `Html`, and
//! `script_tags_markup` / `head_markup` / `render_page_markup`.
//!
//! A build script needs `sofi` with the `askama` feature as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi::askama::Errors> {
//!     sofi::askama::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```

use std::path::PathBuf;

use quote::quote;

use crate::backend::{self, Element, Helper};
pub use crate::{Codegen, Errors};

/// The elements of a manifest, generated with [`Askama`].
pub type Elements = crate::Elements<Askama>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Askama`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Elements::build(manifest)
}

/// `askama::filters::HtmlSafe` and `askama::FastWritable` for each element,
/// `Html`, and `script_tags_markup`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Askama;

impl backend::Generator for Askama {
    const NAME: &'static str = "askama";
    const NOTE: &'static str = " Needs the `askama` crate.";

    fn reserved_component_types(&self, _elements: &[Element]) -> Vec<&'static str> {
        vec!["SafeHtml"]
    }

    fn element_items(&self, element: &backend::ElementCode<'_>) -> backend::BackendOutput {
        let name = element.struct_name;
        backend::BackendOutput {
            tokens: quote! {
                impl ::askama::filters::HtmlSafe for #name {}

                impl ::askama::FastWritable for #name {
                    fn write_into(
                        &self,
                        dest: &mut dyn core::fmt::Write,
                        _values: &dyn ::askama::Values,
                    ) -> ::askama::Result<()> {
                        Ok(self.write_html(dest)?)
                    }
                }
            },
            ..backend::BackendOutput::default()
        }
    }

    fn module_items(&self, module: &backend::ModuleCode<'_>) -> backend::BackendOutput {
        askama_module_items(module)
    }
}

fn askama_module_items(module: &backend::ModuleCode<'_>) -> backend::BackendOutput {
    let mut output = backend::BackendOutput::default();
    let html_impls = if let Some(html) = module.html {
        crate::claim(&mut output.helpers, Helper::WriteEscaped);
        html_safe_impl(html)
    } else {
        quote! {}
    };
    let scripts = module.tag.map(script_markup);
    output.tokens = quote! {
        #html_impls
        #scripts
    };
    output
}

fn html_safe_impl(html: &proc_macro2::Ident) -> proc_macro2::TokenStream {
    quote! {
        impl ::askama::filters::HtmlSafe for #html {}

        impl ::askama::FastWritable for #html {
            fn write_into(
                &self,
                dest: &mut dyn core::fmt::Write,
                _values: &dyn ::askama::Values,
            ) -> ::askama::Result<()> {
                match self {
                    Self::Text(text) => Ok(write_escaped(dest, text)?),
                    Self::Raw(html) => Ok(dest.write_str(html)?),
                }
            }
        }
    }
}

/// Askama safe-HTML wrapper and markup helpers for a page that registers tags through import maps.
fn script_markup(tag: &proc_macro2::Ident) -> proc_macro2::TokenStream {
    quote! {
        /// Pre-escaped HTML markup that Askama renders without further escaping.
        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        pub struct SafeHtml(pub String);

        impl core::fmt::Display for SafeHtml {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for SafeHtml {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl ::askama::filters::HtmlSafe for SafeHtml {}

        impl ::askama::FastWritable for SafeHtml {
            fn write_into(
                &self,
                dest: &mut dyn core::fmt::Write,
                _values: &dyn ::askama::Values,
            ) -> ::askama::Result<()> {
                Ok(dest.write_str(&self.0)?)
            }
        }

        /// [`script_tags`] wrapped as [`SafeHtml`].
        #[must_use]
        pub fn script_tags_markup(tags: &[#tag]) -> SafeHtml {
            SafeHtml(script_tags(tags))
        }

        /// [`import_map`] wrapped as [`SafeHtml`].
        #[must_use]
        pub fn import_map_markup() -> SafeHtml {
            SafeHtml(import_map())
        }

        /// [`preload_tags`] wrapped as [`SafeHtml`].
        #[must_use]
        pub fn preload_tags_markup(tags: &[#tag]) -> SafeHtml {
            SafeHtml(preload_tags(tags))
        }

        /// [`head_tags`] wrapped as [`SafeHtml`].
        #[must_use]
        pub fn head_markup(tags: &[#tag]) -> SafeHtml {
            SafeHtml(head_tags(tags))
        }

        /// [`render_page`] with its head tags wrapped as [`SafeHtml`].
        #[must_use]
        pub fn render_page_markup<R>(render: impl FnOnce() -> R) -> (R, SafeHtml) {
            let (out, head) = render_page(render);
            (out, SafeHtml(head))
        }
    }
}
