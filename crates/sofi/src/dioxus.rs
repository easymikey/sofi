//! Generates custom-element components for the Dioxus web renderer (`dioxus` 0.7 `web` + `mounted`).
//!
//! Emits `pub mod components` with typed attribute, JS property, `on_<event>`, and `on_ref` props.
//!
//! ```no_run
//! fn main() -> Result<(), sofi::dioxus::Errors> {
//!     sofi::dioxus::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```

use std::path::PathBuf;

pub use sofi_codegen::Dioxus;

pub use crate::{Codegen, Errors};

/// Selects and generates manifest elements with [`Dioxus`].
pub type Elements = crate::Elements<Dioxus>;

/// Writes `$OUT_DIR/elements.rs` from `manifest` with [`Dioxus`] and prints Cargo watch directives.
///
/// # Errors
///
/// Returns [`Errors`] if reading, generating, or writing fails.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), sofi::dioxus::Errors> {
/// sofi::dioxus::build("vendor/custom-elements.json")
/// # }
/// ```
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Elements::build(manifest)
}
