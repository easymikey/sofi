//! Askama bindings for server-rendered HTML.
//!
//! [`Askama`] implements `askama::filters::HtmlSafe`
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

pub use sofi_codegen::Askama;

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
