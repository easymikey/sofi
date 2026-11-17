//! Rust types from a Custom Elements Manifest: the library a build script
//! uses. The `sofi` command is the `sofi-cli` crate.
//!
//! A build script depends on this crate under `[build-dependencies]` and names
//! the backends it generates for:
//! `sofi = { version = "0.1", default-features = false, features = ["maud"] }`.
//!
//! ```no_run
//! // build.rs
//! fn main() -> Result<(), sofi::Errors> {
//!     sofi::maud::build("../ui-kit/custom-elements.json")
//! }
//! ```
//!
//! A build script describes the elements to generate with [`Elements`] and
//! places the module with [`Codegen`]; [`Codegen::run`] writes it under `OUT_DIR`.
//! [`html::Elements`] selects the elements with or without a backend feature:
//!
//! ```no_run
//! use sofi::{Codegen, html};
//!
//! Codegen::file(
//!     "elements.rs",
//!     html::Elements::new(
//!         "node_modules/@shoelace-style/shoelace/dist/custom-elements.json",
//!     )
//!     .only(["sl-*"]),
//! )
//! .run()?;
//! # Ok::<(), sofi::Errors>(())
//! ```
//!
//! [`Codegen::write_to`] writes under another directory and [`Codegen::check`]
//! reports the [`Effect`]s without writing; [`Elements::generate`] returns the
//! module of one manifest, whose `Display` is the code. The generated module
//! is included with `include!(concat!(env!("OUT_DIR"), "/elements.rs"))`.
#![cfg_attr(docsrs, feature(doc_cfg))]

pub mod backend;
mod codegen;
mod custom_data;
#[cfg(feature = "dioxus")]
pub mod dioxus;
mod error;
mod files;
#[cfg(feature = "leptos")]
pub mod leptos;
mod lint;
mod manifest;
#[cfg(feature = "maud")]
pub mod maud;
mod model;
mod packages;
mod plan;
#[cfg(test)]
mod test_support;

pub use backend::Unsupported;
pub use backend::{Backend, Content, Equality, Html, Interop, Scripts, Setters, obeys_name_law};
pub use custom_data::{CustomDataData, CustomDataElement, CustomDataName, EditorAttribute};
pub use error::{Diagnostic, Error, Errors, GlobProblem, PlacementProblem, RenameProblem};
pub use lint::{Linter, MarkupError, MarkupErrorKind, Syntax};
pub use manifest::tag::{InvalidTagName, TagName};
#[doc(hidden)]
pub use packages::exports::package_file;
pub use packages::{Cache, PackageDir};
pub use plan::diff::{Change, Magnitude, diff};
pub use plan::elements::{Elements, html};
pub use plan::import_map::ImportBase;
pub use plan::placement::{Codegen, Effect, FeatureTable, Input};
pub use sofi_types::package::{Pin, Pins};

/// Adds `key` to `set`; whether it was new.
#[expect(
    clippy::disallowed_methods,
    reason = "the generator's bookkeeping sets change in place; rebuilding one per item is quadratic"
)]
pub(crate) fn claim<T: Ord>(set: &mut std::collections::BTreeSet<T>, key: T) -> bool {
    set.insert(key)
}

/// The generated module and what the person running sofi should hear about.
#[derive(Debug)]
pub struct Generated {
    /// What went wrong without stopping generation.
    pub diagnostics: Vec<Diagnostic>,
    /// The `.d.ts` files read to resolve named types, the lock and the
    /// cached package.json files of the import map, sorted.
    pub read_files: Vec<Input>,
    /// What a [`Codegen`] needs to place the module.
    parts: plan::placement::Parts,
}

impl std::fmt::Display for Generated {
    /// The one-file Rust module.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.parts.printed.code())
    }
}

// Carries the `compile_fail` doctests of tests/compile_fail.md: what generated
// code must not offer is pinned by the compiler, not by text.
#[cfg(doctest)]
#[doc = include_str!("../tests/compile_fail.md")]
struct CompileFail;
