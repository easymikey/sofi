//! Typed errors at the boundary between the pure core and the host.

use std::{
    io,
    path::{Path, PathBuf},
};

use sofi_core::{
    config::{self, Problem},
    fetch::{self, RegistryError},
    package_name::PackageName,
    range::ParseError,
    resolve,
    validated::NonEmptyVec,
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("invalid Sofi configuration")]
    Configuration(NonEmptyVec<Problem>),
    #[error(transparent)]
    Edit(#[from] config::Error),
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error(transparent)]
    Resolve(#[from] resolve::Error),
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error(transparent)]
    Fetch(Box<fetch::Error>),
    #[error(transparent)]
    Build(Box<sofi::build::BuildError>),
    #[error("cannot access {}", diagnostic_path(.path))]
    File { path: PathBuf, source: io::Error },
    #[error("cannot edit {} because it changed or another edit is in progress", diagnostic_path(.0))]
    Conflict(PathBuf),
    #[error("could not roll back an earlier write: {reason}")]
    Rollback {
        #[source]
        failure: Box<Self>,
        reason: Box<Self>,
    },
    #[error("invalid package.json at {}", diagnostic_path(.path))]
    Package { path: PathBuf, source: serde_json::Error },
    #[error("{} does not declare the expected package name", diagnostic_path(.0))]
    PackageName(PathBuf),
    #[error("{0} is not a dependency of this project")]
    Unknown(PackageName),
    #[error("offline mode: {0} is not in the cache")]
    Offline(PackageName),
    #[error("cannot write command output")]
    Output(#[from] io::Error),
    #[error("{0}")]
    Invalid(&'static str),
}

// Paths are printed without quotes, so check the complete argument before formatting.
fn diagnostic_path(path: &Path) -> std::path::Display<'_> {
    if path.to_str().is_some_and(crate::sensitive) {
        Path::new("<redacted URL>").display()
    } else {
        path.display()
    }
}

impl From<NonEmptyVec<Problem>> for Error {
    fn from(problems: NonEmptyVec<Problem>) -> Self {
        Self::Configuration(problems)
    }
}

impl From<fetch::Error> for Error {
    fn from(error: fetch::Error) -> Self {
        Self::Fetch(Box::new(error))
    }
}

impl From<sofi::build::BuildError> for Error {
    fn from(error: sofi::build::BuildError) -> Self {
        Self::Build(Box::new(error))
    }
}
