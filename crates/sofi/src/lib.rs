//! Rust types from a Custom Elements Manifest: the `sofi` command and the
//! library a build script uses.
//!
//! Install the command with `cargo install sofi`. A build script depends on
//! the library without the command and names the backends it generates for:
//! `sofi = { version = "0.1", default-features = false, features = ["maud"] }`
//! under `[build-dependencies]`.
//!
//! ```ignore
//! // build.rs
//! fn main() -> Result<(), sofi::Errors> {
//!     sofi::maud::build(
//!         "node_modules/@shoelace-style/shoelace/dist/custom-elements.json",
//!     )
//! }
//! ```
#![cfg_attr(docsrs, feature(doc_cfg))]

pub use sofi_core::{Effect, Error, Errors, Plan, html};
#[cfg(feature = "dioxus")]
#[doc(inline)]
pub use sofi_dioxus as dioxus;
#[cfg(feature = "leptos")]
#[doc(inline)]
pub use sofi_leptos as leptos;
#[cfg(feature = "maud")]
#[doc(inline)]
pub use sofi_maud as maud;
