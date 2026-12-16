//! What a run fails with: one enum over the shared modules' errors, and the
//! bound a plan step's error must meet.

use core::fmt;
use miette::Diagnostic;

use crate::{advisory, command, config, elements, fetch, file, npmrc, registry, resolve};

pub(crate) fn separated(items: &[impl fmt::Display], separator: &str) -> impl fmt::Display {
    fmt::from_fn(move |f| write_separated(f, items, separator))
}

fn write_separated(
    f: &mut fmt::Formatter<'_>,
    items: &[impl fmt::Display],
    separator: &str,
) -> fmt::Result {
    let mut prefix = "";
    for item in items {
        write!(f, "{prefix}{item}")?;
        prefix = separator;
    }
    Ok(())
}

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
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// A file or a directory.
    #[error("cannot use the files of the project")]
    File(
        #[from]
        #[diagnostic_source]
        file::Error,
    ),
    /// The config file, every problem of it.
    #[error("cannot use the config file")]
    #[diagnostic(code(SOFI0221))]
    Config {
        /// Everything wrong with the text.
        #[related]
        problems: Vec<config::Problem>,
    },
    /// An `.npmrc`.
    #[error("cannot registry the packages")]
    Npmrc(
        #[from]
        #[diagnostic_source]
        npmrc::Error,
    ),
    /// The search for versions.
    #[error("cannot resolve the dependencies")]
    Resolve(
        #[from]
        #[diagnostic_source]
        resolve::Error,
    ),
    /// A registry that did not hand a packument over.
    #[error("cannot ask the registry")]
    Registry(
        #[from]
        #[diagnostic_source]
        fetch::RegistryError,
    ),
    /// What a registry sent is no packument.
    #[error("cannot read what the registry sent")]
    Packument(
        #[from]
        #[diagnostic_source]
        registry::Error,
    ),
    /// The advisories.
    #[error("cannot audit the packages")]
    Audit(
        #[from]
        #[diagnostic_source]
        advisory::Error,
    ),
    /// A package that did not get into the cache.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Fetch(#[from] fetch::Error),
    /// The elements of a manifest.
    #[error("cannot describe the elements")]
    Elements(
        #[from]
        #[diagnostic_source]
        elements::Error,
    ),
    /// The error of a command's own steps, under its own head line.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Command(command::Error),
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
        use command::lint::Error::Config as LintConfig;
        match self {
            Self::Command(
                command::Error::Generate(error) | command::Error::Lint(LintConfig(error)),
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
