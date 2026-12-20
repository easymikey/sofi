//! The dioxus backend of sofi: [`Dioxus`] adds Dioxus components
//! wrapping the custom elements (web renderer).
//!
//! `rsx!` in Dioxus 0.7 has no listener for arbitrary custom-element
//! events, so each event is an `on_<event>` prop attached in `onmounted`
//! with `addEventListener`; the closures live until the component unmounts.
//! Read-write JS properties are props set with `Reflect::set` on mount and
//! on every render after it when the value changed (`Object.is`). The optional
//! `on_ref` callback receives the typed handle after initial properties and listeners are set.
//!
//! A build script needs `sofi` with the `dioxus` feature as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi::dioxus::Errors> {
//!     sofi::dioxus::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a glob or a rename rule that does not parse fails where it
//! is parsed:
//!
//! ```no_run
//! use sofi::dioxus::{Elements, Codegen};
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
//! use sofi::dioxus::{Elements, Errors, Codegen};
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
//! dioxus = { version = "0.7", features = ["web", "mounted"] }
//! wasm-bindgen = "0.2"
//! js-sys = "0.3"
//! web-sys = { version = "0.3", features = ["CustomEvent", "Element", "Event", "EventTarget"] }
//! ```
//!
//! The crate includes the file and uses the components in `rsx!`:
//!
//! ```ignore
//! include!(concat!(env!("OUT_DIR"), "/elements.rs"));
//! rsx! { components::XButton { disabled: true, "Go" } }
//! ```

use std::path::PathBuf;

pub use crate::{Codegen, Errors};
pub use sofi_codegen::Dioxus;

/// The elements of a manifest, generated with [`Dioxus`].
pub type Elements = crate::Elements<Dioxus>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Dioxus`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Elements::build(manifest)
}
