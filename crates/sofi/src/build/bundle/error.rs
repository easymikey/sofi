use std::{
    io,
    path::{Path, PathBuf},
};

/// Describes a failure to register, trace or bundle browser modules.
///
/// # Examples
///
/// ```
/// use sofi::build::bundle::{BundleError, PackageRegistry, bundle_esm};
/// # fn main() -> Result<(), BundleError> {
/// let registry = PackageRegistry::new(&[], &[])?;
/// if let Err(BundleError::Parse { path, message }) = bundle_esm(&registry, &["ui".into()]) {
///     eprintln!("{}: {message}", path.display());
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BundleError {
    /// A required package manifest contains invalid JSON.
    #[error("invalid package manifest {}: {source}", path.display())]
    PackageManifest {
        /// The package.json file.
        path: PathBuf,
        /// The JSON syntax error.
        source: serde_json::Error,
    },
    /// A local library declares an invalid package name.
    #[error("invalid package name in {}: {source}", path.display())]
    InvalidPackageName {
        /// The package.json file.
        path: PathBuf,
        /// The validation error with URL credentials removed.
        source: sofi_types::range::ParseError,
    },
    /// A module or manifest could not be read.
    #[error("{}{}: {source}", read_context(.path), path.display())]
    Io {
        /// The file being read.
        path: PathBuf,
        /// The underlying read failure.
        source: io::Error,
    },
    /// A requested module could not be resolved inside the registered packages.
    #[error("{0}")]
    Resolve(String),
    /// A JavaScript module could not be parsed.
    #[error("failed to parse {}: {message}", path.display())]
    Parse {
        /// The module being parsed.
        path: PathBuf,
        /// The first JavaScript parser diagnostic.
        message: String,
    },
    /// A JSON module could not be decoded.
    #[error("invalid JSON module {}: {source}", path.display())]
    JsonModule {
        /// The module being parsed.
        path: PathBuf,
        /// The JSON decoding error.
        source: serde_json::Error,
    },
    /// The traced modules could not be linked into a self-contained bundle.
    #[error("{0}")]
    Link(String),
    /// An explicitly requested stylesheet optimization failed.
    #[cfg(feature = "minify-css")]
    #[doc(hidden)]
    #[error(transparent)]
    Css(#[from] crate::build::bundle::css::CssError),
}

impl BundleError {
    pub(in crate::build) fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::PackageManifest { .. }
            | Self::InvalidPackageName { .. }
            | Self::Io { .. }
            | Self::Resolve(_)
            | Self::Parse { .. }
            | Self::JsonModule { .. }
            | Self::Link(_) => "SOFI0822",
            #[cfg(feature = "minify-css")]
            Self::Css(source) => source.diagnostic_code(),
        }
    }
}

fn read_context(path: &Path) -> &'static str {
    if path.ends_with("package.json") {
        "cannot read package manifest "
    } else {
        "cannot read JS module "
    }
}
