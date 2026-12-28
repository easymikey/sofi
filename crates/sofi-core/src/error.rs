//! Command errors and error bounds for plan steps.

use crate::diagnostics::Diagnostic;

use crate::{advisory, command, config, elements, fetch, file, npmrc, registry, resolve};

/// Why a run failed: what could not be done, over the module's own error.
/// One variant per shared module.
///
/// # Examples
///
/// ```
/// # use sofi_core::{error::Error, file};
/// let error = Error::from(file::Error::Missing { path: "sofi.toml".into() });
/// assert_eq!(error.to_string(), "cannot use the files of the project");
/// ```
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file or a directory.
    #[error("cannot use the files of the project")]
    File(#[from] file::Error),
    /// The config file, every problem of it.
    #[error("cannot use the config file")]
    Config {
        /// Everything wrong with the text.
        problems: Vec<config::Problem>,
    },
    /// An `.npmrc`.
    #[error("cannot registry the packages")]
    Npmrc(#[from] npmrc::Error),
    /// The search for versions.
    #[error("cannot resolve the dependencies")]
    Resolve(#[from] resolve::Error),
    /// A registry that did not hand a packument over.
    #[error("cannot ask the registry")]
    Registry(#[from] fetch::RegistryError),
    /// What a registry sent is no packument.
    #[error("cannot read what the registry sent")]
    Packument(#[from] registry::Error),
    /// The advisories.
    #[error("cannot audit the packages")]
    Audit(#[from] advisory::Error),
    /// A package that did not get into the cache.
    #[error(transparent)]
    Fetch(#[from] fetch::Error),
    /// The elements of a manifest.
    #[error("cannot describe the elements")]
    Elements(#[from] elements::Error),
    /// The error of a command's own steps, under its own head line.
    #[error(transparent)]
    Command(command::Error),
}

impl Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::File(inner) => Details::default().caused_by(inner),
            Self::Config { problems } => Details::coded("SOFI0221").with_related(problems),
            Self::Npmrc(inner) => Details::default().caused_by(inner),
            Self::Resolve(inner) => Details::default().caused_by(inner),
            Self::Registry(inner) => Details::default().caused_by(inner),
            Self::Packument(inner) => Details::default().caused_by(inner),
            Self::Audit(inner) => Details::default().caused_by(inner),
            Self::Fetch(inner) => inner.details(),
            Self::Elements(inner) => Details::default().caused_by(inner),
            Self::Command(inner) => inner.details(),
        }
    }
}

impl From<Vec<config::Problem>> for Error {
    fn from(problems: Vec<config::Problem>) -> Self {
        Self::Config { problems }
    }
}

impl From<config::Error> for Error {
    fn from(error: config::Error) -> Self {
        Self::Config { problems: vec![config::Problem::File(error)] }
    }
}

impl Error {
    /// The reports to draw one after the other: each problem of the config
    /// file and of the entries of `sofi gen` is a report of its own, any other
    /// error is one.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{error::Error, file};
    /// let error = Error::from(file::Error::Missing { path: "sofi.toml".into() });
    /// assert_eq!(error.separately().len(), 1);
    /// ```
    #[must_use]
    pub fn separately(self) -> Vec<Box<dyn Diagnostic + Send + Sync>> {
        match self {
            Self::Command(
                command::Error::Generate(error)
                | command::Error::Lint(command::lint::Error::Config(error)),
            ) => error.separately(),
            other @ (Self::File(_)
            | Self::Config { .. }
            | Self::Npmrc(_)
            | Self::Resolve(_)
            | Self::Registry(_)
            | Self::Packument(_)
            | Self::Audit(_)
            | Self::Fetch(_)
            | Self::Elements(_)
            | Self::Command(_)) => vec![Box::new(other)],
        }
    }
}

/// An error a pure step may fail with: one `Error` has a variant for.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an error a plan can fail with",
    label = "this step fails with `{Self}`",
    note = "a step fails with the error of a shared module: a variant of `error::Error`"
)]
pub trait Fault: Into<Error> {}

#[diagnostic::do_not_recommend]
impl<E: Into<Error>> Fault for E {}
