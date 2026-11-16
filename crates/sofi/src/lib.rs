//! Rust types from a Custom Elements Manifest: the `sofi` command and the
//! library a build script uses.
//!
//! Install the command with `cargo install sofi`. A build script depends on
//! the library without the command and names the backends it generates for:
//! `sofi = { version = "0.1", default-features = false, features = ["maud"] }`
//! under `[build-dependencies]`.
//!
//! ```no_run
//! // build.rs
//! fn main() -> Result<(), sofi::Errors> {
//!     sofi::maud::build("../ui-kit/custom-elements.json")
//! }
//! ```
//!
//! [`Codegen`] places the module and [`html::Elements`] selects the elements,
//! with or without a backend feature:
//!
//! ```no_run
//! use sofi::{Codegen, html};
//!
//! Codegen::file("elements.rs", html::Elements::new("../ui-kit/custom-elements.json").only(["ui-*"]))
//!     .run()?;
//! # Ok::<(), sofi::Errors>(())
//! ```
//!
//! The generated module is included with
//! `include!(concat!(env!("OUT_DIR"), "/elements.rs"))`.
#![cfg_attr(docsrs, feature(doc_cfg))]

pub use sofi_codegen::{Codegen, Effect, Error, Errors, html};
#[cfg(feature = "dioxus")]
#[doc(inline)]
pub use sofi_dioxus as dioxus;
#[cfg(feature = "leptos")]
#[doc(inline)]
pub use sofi_leptos as leptos;
#[cfg(feature = "maud")]
#[doc(inline)]
pub use sofi_maud as maud;
