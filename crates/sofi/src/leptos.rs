//! The leptos backend of sofi: [`Leptos`] adds a `components` module with
//! one `#[component]` per element, wrapping the custom element for client-side
//! rendering. The optional `on_ref` callback receives the mounted element's typed handle.
//! Named slots are `ViewFn` props, so a closure can be passed.
//!
//! Attributes and properties are `Option<Signal<T>>` props: `into` takes a
//! plain value, a signal or a memo, and `None` leaves the element's own
//! default. JS-only property types are `!Send`, so their signals use
//! `LocalStorage`.
//!
//! The generator reserves the unhyphenated `on` prefix in attribute names,
//! regardless of case, because browsers treat inline event attributes as code.
//! This also skips ordinary names such as `once`. Manifest events still
//! produce typed callback props.
//!
//! A build script needs `sofi` with the `leptos` feature as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi::leptos::Errors> {
//!     sofi::leptos::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a glob or a rename rule that does not parse fails where it
//! is parsed:
//!
//! ```no_run
//! use sofi::leptos::{Elements, Codegen};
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
//! use sofi::leptos::{Elements, Errors, Codegen};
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
//! The generated code needs these `[dependencies]`:
//!
//! ```toml
//! leptos = { version = "0.8", features = ["csr"] }
//! wasm-bindgen = "0.2"
//! js-sys = "0.3"
//! web-sys = { version = "0.3", features = ["CustomEvent", "Element"] }
//! ```
//!
//! The crate includes the file and uses the components in `view!`:
//!
//! ```ignore
//! include!(concat!(env!("OUT_DIR"), "/elements.rs"));
//! view! { <components::XButton disabled=true>"Go"</components::XButton> }
//! ```

use std::path::PathBuf;

pub use crate::{Codegen, Errors};
pub use sofi_codegen::Leptos;

/// The elements of a manifest, generated with [`Leptos`].
pub type Elements = crate::Elements<Leptos>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Leptos`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Elements::build(manifest)
}
