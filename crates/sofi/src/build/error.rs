//! Failures of the Cargo adapter, before an error is rendered by a build script.
use crate::PackageId;
use sofi_core::config::Problem;
use std::{fmt, io, path::PathBuf};

/// The stage that stopped a Cargo bundle build. Match variants to suggest a repair;
/// retain the source error when reporting a filesystem, manifest or codegen failure.
///
/// # Examples
/// ```no_run
/// use sofi::build::{BuildError, sync_used_bundle};
/// if let Err(BuildError::MissingPackage(package)) = sync_used_bundle() {
///     eprintln!("Fetch {package} on a connected machine first");
/// }
/// ```
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    /// A required Cargo build-script variable was absent.
    #[error("missing {0}; run from a Cargo build script")]
    Environment(&'static str),
    /// The Cargo manifest or standalone configuration could not be read as a config file.
    #[error("{0}")]
    ConfigFile(#[source] Box<sofi_core::file::Error>),
    /// A config parsed but its schema or dependency entries were invalid.
    #[error("invalid Sofi configuration in {}: {}", path.display(), descriptions(.problems))]
    Configuration {
        /// The selected config file.
        path: PathBuf,
        /// All diagnostics, retaining their individual sources.
        problems: Vec<Problem>,
    },
    /// A pin must be fetched before an offline build can use it.
    #[error("Package {0} not in cache; run 'sofi fetch'")]
    MissingPackage(PackageId),
    /// A configured library could not be resolved from its local package.
    #[error("cannot load {name}: {source}")]
    Library {
        /// The dependency key.
        name: crate::PackageName,
        /// The local resolution or I/O error.
        source: io::Error,
    },
    /// Bindings could not be generated for a particular manifest.
    #[error("cannot generate bindings from {}: {source}", manifest.display())]
    Codegen {
        /// The CEM used by codegen.
        manifest: PathBuf,
        /// The detailed generator diagnostics.
        source: Box<crate::Errors>,
    },
    /// Browser entry resolution or JavaScript bundling failed.
    #[error("cannot bundle browser modules: {0}")]
    Bundle(String),
    /// Invalid requested configuration or inputs.
    #[error("{0}")]
    InvalidInput(String),
    /// A filesystem operation on a known input or output path failed.
    #[error("cannot access {}: {source}", path.display())]
    Path {
        /// The path that could not be used.
        path: PathBuf,
        /// The original error including its operating-system error code.
        source: io::Error,
    },
    /// A generated output or build input could not be accessed.
    #[error("bundle I/O: {0}")]
    Io(#[from] io::Error),
    /// The fingerprint could not be serialized.
    #[error("cannot persist bundle fingerprint: {0}")]
    Fingerprint(#[from] serde_json::Error),
}

// Rust reports a build script's `main() -> Result` using Debug; keep the repair hint visible.
impl fmt::Debug for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

fn descriptions(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|problem| {
            std::error::Error::source(problem)
                .map(|cause| format!("{problem}: {cause}"))
                .unwrap_or_else(|| problem.to_string())
        })
        .collect::<Vec<_>>()
        .join("\n")
}
