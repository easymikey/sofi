//! Rust types from a Custom Elements Manifest.
//!
//! A build script describes the elements to generate with [`Elements`] and
//! places the module with [`Plan`]; [`Plan::run`] writes it under `OUT_DIR`.
//!
//! ```no_run
//! use sofi_core::{Plan, html};
//!
//! Plan::file(
//!     "elements.rs",
//!     html::Elements::new(
//!         "node_modules/@shoelace-style/shoelace/dist/custom-elements.json",
//!     )
//!     .only(["sl-*"]),
//! )
//! .run()?;
//! # Ok::<(), sofi_core::Errors>(())
//! ```
//!
//! [`Plan::write_to`] writes under another directory and [`Plan::check`]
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

use std::path::PathBuf;

pub use backend::Unsupported;
pub use backend::{Backend, Content, Equality, Html, Interop, Scripts, Setters};
pub use custom_data::{CustomDataData, CustomDataElement, CustomDataName, EditorAttribute};
pub use error::{Diagnostic, Error, Errors, GlobProblem, PlacementProblem, RenameProblem};
pub use lint::{Finding, FindingKind, Linter, Syntax};
pub use manifest::tag::{InvalidTagName, TagName};
#[doc(hidden)]
pub use packages::{cache_root, package_dir};
pub use plan::diff::{Change, Impact, diff};
pub use plan::elements::{Elements, html};
pub use plan::import_map::ImportBase;
pub use plan::placement::{Effect, FeatureTable, Plan};

/// The generated module and what the person running sofi should hear about.
#[derive(Debug)]
pub struct Generated {
    /// The Rust module.
    pub code: String,
    /// What went wrong without stopping generation.
    pub diagnostics: Vec<Diagnostic>,
    /// The `.d.ts` files read to resolve named types, sorted.
    pub read_files: Vec<PathBuf>,
    /// What a [`Plan`] needs to place the module.
    parts: plan::placement::Parts,
}

impl std::fmt::Display for Generated {
    /// The one-file Rust module.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code)
    }
}

impl Generated {
    /// `self`, or [`Error::NothingSelected`] when the module emits no
    /// element; `manifest` is the manifest as given.
    pub(crate) fn nonempty(self, manifest: &str) -> Result<Self, Errors> {
        let hint = self.diagnostics.iter().find_map(closest_glob);
        let selected = !self.elements().is_empty();
        let nothing = Error::NothingSelected { manifest: PathBuf::from(manifest), hint };
        selected.then_some(self).ok_or_else(|| nothing.into())
    }

    /// The elements the module emits, under their renamed tags.
    pub(crate) fn elements(&self) -> &[model::Element] {
        &self.parts.elements
    }

    /// What went wrong without stopping generation.
    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter()
    }
}

/// The closest tag an unused glob was meant to match, for a hint.
fn closest_glob(diagnostic: &Diagnostic) -> Option<String> {
    let Diagnostic::UnusedGlob { closest, .. } = diagnostic else {
        return None;
    };
    closest.as_ref().map(ToString::to_string)
}

// Carries the `compile_fail` doctests of tests/compile_fail.md: what generated
// code must not offer is pinned by the compiler, not by text.
#[cfg(doctest)]
#[doc = include_str!("../tests/compile_fail.md")]
struct CompileFail;
