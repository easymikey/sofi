//! Rust types from a Custom Elements Manifest.

mod emit;
mod ir;
mod manifest;

use std::path::PathBuf;

/// Everything that can stop a `sofi gen` run.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The manifest file could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The output file could not be written.
    #[error("cannot write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The manifest is not valid JSON of the expected shape.
    #[error("invalid manifest: {0}")]
    Manifest(#[from] serde_json::Error),
    /// A name in the manifest produced Rust that does not parse.
    #[error("cannot emit Rust: {0}")]
    Emit(#[from] syn::Error),
}

/// Generates the Rust module for the manifest JSON; `source` names it in the
/// header.
///
/// # Errors
///
/// [`Error::Manifest`] for malformed JSON, [`Error::Emit`] when a name yields
/// invalid Rust.
pub fn generate(manifest_json: &str, source: &str) -> Result<String, Error> {
    let manifest: manifest::Manifest = serde_json::from_str(manifest_json)?;
    let elements = ir::elements(&manifest);
    emit::file(&elements, source)
}

/// How many attributes the manifest has and which type texts fall back to
/// `Unknown`, with their use counts, most used first.
#[derive(Debug)]
pub struct TypeCoverage {
    /// All attributes of all elements.
    pub attributes: usize,
    /// Unmodelled type texts and how many attributes use each.
    pub unknown: Vec<(String, usize)>,
}

/// Counts the attribute type texts that map to `Unknown`.
///
/// # Errors
/// [`Error::Manifest`] for malformed JSON.
pub fn type_coverage(manifest_json: &str) -> Result<TypeCoverage, Error> {
    let manifest: manifest::Manifest = serde_json::from_str(manifest_json)?;
    let elements = ir::elements(&manifest);
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    let mut attributes = 0;
    for attribute in elements.iter().flat_map(|element| &element.attributes) {
        attributes += 1;
        if let ir::Kind::Unknown(text) = &attribute.ty.kind {
            *counts.entry(text.clone()).or_default() += 1;
        }
    }
    let mut unknown: Vec<_> = counts.into_iter().collect();
    unknown.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(TypeCoverage {
        attributes,
        unknown,
    })
}
