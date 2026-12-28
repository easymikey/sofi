//! Generates client-side Leptos components (`leptos` 0.8 `csr`).
//!
//! Emits `pub mod components` with `Signal` attribute/property props, `ViewFn` named slots, and `on_ref` handles.
//!
//! ```no_run
//! fn main() -> Result<(), sofi::leptos::Errors> {
//!     sofi::leptos::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```

use std::path::PathBuf;

pub use sofi_codegen::Leptos;

pub use crate::{Codegen, Errors};

/// Selects and generates manifest elements with [`Leptos`].
pub type Elements = crate::Elements<Leptos>;

/// Writes `$OUT_DIR/elements.rs` from `manifest` with [`Leptos`] and prints Cargo watch directives.
///
/// # Errors
///
/// Returns [`Errors`] if reading, generating, or writing fails.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), sofi::leptos::Errors> {
/// sofi::leptos::build("vendor/custom-elements.json")
/// # }
/// ```
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Elements::build(manifest)
}
