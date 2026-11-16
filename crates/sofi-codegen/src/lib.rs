//! Rust types from a Custom Elements Manifest.
//!
//! A build script describes the elements to generate with [`Elements`] and
//! places the module with [`Codegen`]; [`Codegen::run`] writes it under `OUT_DIR`.
//!
//! ```no_run
//! use sofi_codegen::{Codegen, html};
//!
//! Codegen::file(
//!     "elements.rs",
//!     html::Elements::new(
//!         "node_modules/@shoelace-style/shoelace/dist/custom-elements.json",
//!     )
//!     .only(["sl-*"]),
//! )
//! .run()?;
//! # Ok::<(), sofi_codegen::Errors>(())
//! ```
//!
//! [`Codegen::write_to`] writes under another directory and [`Codegen::check`]
//! reports the [`Effect`]s without writing; [`Elements::generate`] returns the
//! module of one manifest, whose `Display` is the code.

pub mod backend;
mod codegen;
mod custom_data;
mod error;
mod files;
mod lint;
mod manifest;
mod model;
mod packages;
mod plan;
#[cfg(test)]
mod test_support;

pub use backend::Unsupported;
pub use backend::{Backend, Content, Equality, Html, Interop, Scripts, Setters, obeys_name_law};
pub use custom_data::{CustomDataData, CustomDataElement, CustomDataName, EditorAttribute};
pub use error::{Diagnostic, Error, Errors, GlobProblem, PlacementProblem, RenameProblem};
pub use lint::{Finding, FindingKind, Linter, Syntax};
pub use manifest::tag::{InvalidTagName, TagName};
#[doc(hidden)]
pub use packages::exports::{is_type_only, package_file};
pub use packages::{Cache, PackageDir, Pin};
pub use plan::diff::{Change, Impact, diff};
pub use plan::elements::{Elements, html};
pub use plan::import_map::ImportBase;
pub use plan::placement::{Codegen, Effect, FeatureTable, Input};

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
