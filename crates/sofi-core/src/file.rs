//! Redacted failure information supplied by the host.

use std::path::PathBuf;

use crate::diagnostics::{Details, Diagnostic, coded};

/// Describes a host failure without retaining a request URL or headers.
///
/// # Examples
/// ```
/// let cause = sofi_core::file::Cause("connection refused".into());
/// assert_eq!(cause.to_string(), "connection refused");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Cause(pub String);

/// Holds the build adapter's input before UTF-8 validation.
///
/// # Examples
/// ```
/// let file = sofi_core::file::File::Missing { path: "sofi.toml".into() };
/// assert!(file.into_text().is_err());
/// ```
#[derive(Debug)]
pub enum File {
    /// Bytes supplied by the build host.
    Found {
        /// Configuration path.
        path: PathBuf,
        /// Original data.
        bytes: Vec<u8>,
        /// Unix mode, when available.
        mode: Option<u32>,
    },
    /// The host did not find the file.
    Missing {
        /// Requested path.
        path: PathBuf,
    },
}

impl File {
    /// Returns the path and decoded configuration text.
    ///
    /// # Errors
    /// The file is absent or not UTF-8.
    ///
    /// # Examples
    /// ```
    /// let file = sofi_core::file::File::Found { path: "sofi.toml".into(), bytes: vec![], mode: None };
    /// assert_eq!(file.into_text()?.1, "");
    /// # Ok::<(), sofi_core::file::Error>(())
    /// ```
    pub fn into_text(self) -> Result<(PathBuf, String), Error> {
        match self {
            Self::Missing { path } => Err(Error::Missing { path }),
            Self::Found { path, bytes, .. } => match String::from_utf8(bytes) {
                Ok(text) => Ok((path, text)),
                Err(_) => Err(Error::NotText { path }),
            },
        }
    }
}

/// Reports an unavailable configuration to the build adapter.
///
/// # Examples
/// ```
/// let failure = sofi_core::file::Error::Missing { path: "sofi.toml".into() };
/// assert_eq!(failure.to_string(), "sofi.toml does not exist");
/// ```
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A required file was not found.
    #[error("{} does not exist", path.display())]
    Missing {
        /// Requested path.
        path: PathBuf,
    },
    /// File contents could not be decoded.
    #[error("{} is not UTF-8 text", path.display())]
    NotText {
        /// Configuration path.
        path: PathBuf,
    },
}

impl Diagnostic for Error {
    fn details(&self) -> Details<'_> {
        match self {
            Self::Missing { .. } => coded!("SOFI0105"),
            Self::NotText { .. } => coded!("SOFI0106"),
        }
    }
}
